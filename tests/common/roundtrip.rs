//! The meaning of "equal" for the acceptance criteria, held once.
//!
//! Every test that compares samples, keywords or a scaling pair compares them through this
//! file, and none restates a rule of its own. The rules, from § Acceptance Criteria:
//!
//! - **Native samples, same format**: the same variant and every sample `to_bits()` equal,
//!   through [`Native`], which stores floats as bit patterns. `assert_eq!` on two `Samples`
//!   is never used: it accepts `-0.0 == 0.0` and rejects equal NaN patterns.
//! - **Native samples across a Table 11 pair**: the counterpart type, each sample differing in
//!   exactly the most significant bit, flipped here in integer arithmetic and never by the
//!   crate ([`Native::flipped`], [`assert_crossed_samples`]), and the normalized `f32` bits.
//! - **Keywords**: the ordered sequence of (name, value text, `ValueKind`, comment),
//!   duplicates included ([`Tuple`]), at the scope stated, over the keywords the writer does
//!   not own. A copy of a card the writer owns is compared as a fact, held against the reread
//!   image, and its text and comment only where it is the card.
//! - **Properties and attributes**: the ordered (id, type, value, format, comment) at each
//!   scope, the two compared apart; every `Header` accessor of the reread equal to the planned
//!   image's ([`HEADER_ACCESSORS`]).
//! - **A FITS scaling pair**: the two `f64`s by their bits ([`fits_pair`]).
//!
//! The document diff ([`diff_fits`], [`diff_xisf`]) applies these rules and exactly the four
//! equivalences the losslessness table adopts: an absent comment and an empty one; document
//! scope and "under every image"; the cards of a data-less primary; the interleaving of the two
//! property scopes.

#![allow(dead_code)] // each integration test binary uses a different subset

use astroframe::{Keyword, SampleFormat, SampleSlice, Samples, Scaling, ValueKind};

/// One image's native samples in their own type, floats as their bit patterns, so that the
/// derived comparison is a bit comparison: `==` on floats would call two NaNs unequal and a
/// `+0.0` equal to a `-0.0`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Native {
    U8(Vec<u8>),
    U16(Vec<u16>),
    U32(Vec<u32>),
    U64(Vec<u64>),
    I16(Vec<i16>),
    I32(Vec<i32>),
    I64(Vec<i64>),
    F32(Vec<u32>),
    F64(Vec<u64>),
}

impl Native {
    pub fn len(&self) -> usize {
        match self {
            Native::U8(v) => v.len(),
            Native::U16(v) => v.len(),
            Native::U32(v) => v.len(),
            Native::U64(v) => v.len(),
            Native::I16(v) => v.len(),
            Native::I32(v) => v.len(),
            Native::I64(v) => v.len(),
            Native::F32(v) => v.len(),
            Native::F64(v) => v.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn format(&self) -> SampleFormat {
        match self {
            Native::U8(_) => SampleFormat::U8,
            Native::U16(_) => SampleFormat::U16,
            Native::U32(_) => SampleFormat::U32,
            Native::U64(_) => SampleFormat::U64,
            Native::I16(_) => SampleFormat::I16,
            Native::I32(_) => SampleFormat::I32,
            Native::I64(_) => SampleFormat::I64,
            Native::F32(_) => SampleFormat::F32,
            Native::F64(_) => SampleFormat::F64,
        }
    }

    /// `f32` values by their bits.
    pub fn f32s(values: impl IntoIterator<Item = f32>) -> Native {
        Native::F32(values.into_iter().map(f32::to_bits).collect())
    }

    /// `f64` values by their bits.
    pub fn f64s(values: impl IntoIterator<Item = f64>) -> Native {
        Native::F64(values.into_iter().map(f64::to_bits).collect())
    }

    /// The counterpart under the Table 11 pair of the width: each sample with its most
    /// significant bit inverted, in integer arithmetic, and the type it is stored or reread
    /// as. `U16` written to FITS rereads as this of it, and the reverse.
    pub fn flipped(&self) -> Native {
        match self {
            Native::U16(v) => Native::I16(v.iter().map(|&x| (x ^ 0x8000) as i16).collect()),
            Native::I16(v) => Native::U16(v.iter().map(|&x| (x as u16) ^ 0x8000).collect()),
            Native::U32(v) => Native::I32(v.iter().map(|&x| (x ^ (1 << 31)) as i32).collect()),
            Native::I32(v) => Native::U32(v.iter().map(|&x| (x as u32) ^ (1 << 31)).collect()),
            Native::U64(v) => Native::I64(v.iter().map(|&x| (x ^ (1 << 63)) as i64).collect()),
            Native::I64(v) => Native::U64(v.iter().map(|&x| (x as u64) ^ (1 << 63)).collect()),
            other => panic!("{:?} has no Table 11 counterpart", other.format()),
        }
    }

    /// Samples `from..to`.
    pub fn range(&self, from: usize, to: usize) -> Native {
        match self {
            Native::U8(v) => Native::U8(v[from..to].to_vec()),
            Native::U16(v) => Native::U16(v[from..to].to_vec()),
            Native::U32(v) => Native::U32(v[from..to].to_vec()),
            Native::U64(v) => Native::U64(v[from..to].to_vec()),
            Native::I16(v) => Native::I16(v[from..to].to_vec()),
            Native::I32(v) => Native::I32(v[from..to].to_vec()),
            Native::I64(v) => Native::I64(v[from..to].to_vec()),
            Native::F32(v) => Native::F32(v[from..to].to_vec()),
            Native::F64(v) => Native::F64(v[from..to].to_vec()),
        }
    }

    /// `other` appended, which must be of this variant.
    pub fn extend(&mut self, other: &Native) {
        match (self, other) {
            (Native::U8(a), Native::U8(b)) => a.extend_from_slice(b),
            (Native::U16(a), Native::U16(b)) => a.extend_from_slice(b),
            (Native::U32(a), Native::U32(b)) => a.extend_from_slice(b),
            (Native::U64(a), Native::U64(b)) => a.extend_from_slice(b),
            (Native::I16(a), Native::I16(b)) => a.extend_from_slice(b),
            (Native::I32(a), Native::I32(b)) => a.extend_from_slice(b),
            (Native::I64(a), Native::I64(b)) => a.extend_from_slice(b),
            (Native::F32(a), Native::F32(b)) => a.extend_from_slice(b),
            (Native::F64(a), Native::F64(b)) => a.extend_from_slice(b),
            (a, b) => panic!("{:?} extended by {:?}", a.format(), b.format()),
        }
    }

    /// The samples these are, floats from their bits.
    pub fn to_samples(&self) -> Samples {
        match self {
            Native::U8(v) => Samples::U8(v.clone()),
            Native::U16(v) => Samples::U16(v.clone()),
            Native::U32(v) => Samples::U32(v.clone()),
            Native::U64(v) => Samples::U64(v.clone()),
            Native::I16(v) => Samples::I16(v.clone()),
            Native::I32(v) => Samples::I32(v.clone()),
            Native::I64(v) => Samples::I64(v.clone()),
            Native::F32(v) => Samples::F32(v.iter().map(|&b| f32::from_bits(b)).collect()),
            Native::F64(v) => Samples::F64(v.iter().map(|&b| f64::from_bits(b)).collect()),
        }
    }

    /// An empty run of `format`.
    pub fn empty(format: SampleFormat) -> Native {
        Native::from(Samples::zeroed(format, 0))
    }
}

impl From<Samples> for Native {
    fn from(samples: Samples) -> Native {
        Native::from(samples.as_slice())
    }
}

impl From<&Samples> for Native {
    fn from(samples: &Samples) -> Native {
        Native::from(samples.as_slice())
    }
}

impl From<SampleSlice<'_>> for Native {
    fn from(samples: SampleSlice<'_>) -> Native {
        match samples {
            SampleSlice::U8(v) => Native::U8(v.to_vec()),
            SampleSlice::U16(v) => Native::U16(v.to_vec()),
            SampleSlice::U32(v) => Native::U32(v.to_vec()),
            SampleSlice::U64(v) => Native::U64(v.to_vec()),
            SampleSlice::I16(v) => Native::I16(v.to_vec()),
            SampleSlice::I32(v) => Native::I32(v.to_vec()),
            SampleSlice::I64(v) => Native::I64(v.to_vec()),
            SampleSlice::F32(v) => Native::f32s(v.iter().copied()),
            SampleSlice::F64(v) => Native::f64s(v.iter().copied()),
        }
    }
}

/// The same variant and the same bits, sample for sample; a mismatch names the first sample
/// that differs rather than printing two buffers.
#[track_caller]
pub fn assert_same_samples(got: impl Into<Native>, want: impl Into<Native>, what: &str) {
    let (got, want) = (got.into(), want.into());
    assert_eq!(got.format(), want.format(), "{what}: the sample type");
    assert_eq!(got.len(), want.len(), "{what}: the sample count");
    if got != want {
        let at = (0..got.len())
            .find(|&i| got.range(i, i + 1) != want.range(i, i + 1))
            .expect("a differing sample");
        panic!(
            "{what}: sample {at} differs: got {:?}, want {:?}",
            got.range(at, at + 1),
            want.range(at, at + 1)
        );
    }
}

/// The rule for native samples across formats: `U8`, `F32` and `F64` reread as the same type,
/// every sample `to_bits()` equal; an image under a Table 11 pair rereads as its counterpart,
/// and `want` is flipped here, in integer arithmetic, so that the integer each sample denotes
/// is compared and the crate is never asked to flip it. The normalized half of the rule is the
/// caller's, through [`super::assert_same_bits`], since it needs the reader.
#[track_caller]
pub fn assert_crossed_samples(got: &Native, want: &Native, what: &str) {
    if got.format() == want.format() {
        assert_same_samples(got.clone(), want.clone(), what);
    } else {
        assert_same_samples(got.clone(), want.flipped(), &format!("{what}, flipped"));
    }
}

/// A keyword as the reader reports it: (name, value text, `ValueKind`, comment).
pub type Tuple = (String, String, ValueKind, Option<String>);

pub fn tuple(keyword: &Keyword) -> Tuple {
    (
        keyword.name().to_owned(),
        keyword.value().to_owned(),
        keyword.value_kind(),
        keyword.comment().map(str::to_owned),
    )
}

/// The ordered tuples of a keyword sequence, duplicates included.
pub fn tuples<'a>(keywords: impl IntoIterator<Item = &'a Keyword>) -> Vec<Tuple> {
    keywords.into_iter().map(tuple).collect()
}

/// The tuples a keyword sequence rereads as from XISF, which states a comment on every keyword
/// (§11.6.1): one with none rereads with an empty one, the equivalence the losslessness table
/// adopts for the target.
pub fn xisf_tuples<'a>(keywords: impl IntoIterator<Item = &'a Keyword>) -> Vec<Tuple> {
    keywords
        .into_iter()
        .map(|k| {
            let (name, value, kind, comment) = tuple(k);
            (name, value, kind, Some(comment.unwrap_or_default()))
        })
        .collect()
}

#[track_caller]
pub fn assert_same_keywords<'a, 'b>(
    got: impl IntoIterator<Item = &'a Keyword>,
    want: impl IntoIterator<Item = &'b Keyword>,
    what: &str,
) {
    assert_eq!(tuples(got), tuples(want), "{what}: the keyword tuples");
}

/// A FITS scaling pair by the bits of its two `f64`s; `None` where no pair is reported.
pub fn fits_pair(scaling: Option<Scaling>) -> Option<(u64, u64)> {
    match scaling {
        Some(Scaling::Fits { bscale, bzero }) => Some((bscale.to_bits(), bzero.to_bits())),
        None => None,
        Some(other) => panic!("not a FITS pair: {other:?}"),
    }
}

/// A stated pair by its bits, as [`fits_pair`] reports one.
pub fn pair_bits((bscale, bzero): (f64, f64)) -> Option<(u64, u64)> {
    Some((bscale.to_bits(), bzero.to_bits()))
}

// ------------------------------------------------------------------ the document diff

/// The document against its reread, per category of § The losslessness query → What lossless
/// means, per category: the diff criterion 27, *The query and the write agree*, and criterion
/// 28, *No silent loss*, grade the findings against. It applies the equivalences the table
/// adopts, and every other difference it returns, addressed where the finding that names it
/// must stand. It knows the cells of both targets: [`diff_fits`] and [`diff_xisf`].
#[cfg(all(feature = "read", feature = "write"))]
#[allow(unused_imports)] // each integration test binary uses a different subset
pub use diff::{Address, Category, Difference, HEADER_ACCESSORS, Loss, diff_fits, diff_xisf};

#[cfg(all(feature = "read", feature = "write"))]
mod diff {
    use std::io::Cursor;

    use astroframe::{
        Bounds, BoundsUnavailable, ColorSpace, DisplayFunction, Document, Format, Header,
        ImageReport, ImageSpec, Keyword, Orientation, PixelStorage, Property, PropertyType,
        PropertyValue, Reader, Resolution, SampleFormat, SampleRange, Scaling, ValueKind,
    };

    use super::{Native, Tuple, tuple, xisf_tuples};

    /// A row of the per-category table.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Category {
        Samples,
        Scaling,
        Bounds,
        ColorSpace,
        ChannelLayout,
        Cfa,
        OtherAttributes,
        Keywords,
        Properties,
        Document,
    }

    impl Category {
        /// Whether `samples_lossless()` promises the category; `metadata_lossless()` promises
        /// every other.
        pub fn is_samples(self) -> bool {
            matches!(self, Category::Samples | Category::Scaling)
        }
    }

    /// Where the finding that names a difference stands. A scope of `None` is the document's,
    /// and `Some(i)` image `i`'s; a position indexes that scope's list in
    /// `WritePlan::document()`.
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub enum Address {
        /// `Subject::Samples` on image `i`.
        Samples(usize),
        /// `Subject::Attribute(name)` on image `i`.
        Attribute(usize, &'static str),
        /// `Subject::Keyword` at a position of a scope.
        Keyword(Option<usize>, usize),
        /// The reread holds keywords at a scope that no planned keyword rereads as: what an
        /// `Altered` keyword, or one written without a part, rereads as.
        Extra(Option<usize>),
        /// `Subject::Property` at a position of a scope.
        Property(Option<usize>, usize),
        /// The reread holds properties at a scope that no planned property rereads as.
        ExtraProperties(Option<usize>),
        /// `Subject::Document`, on no image.
        Document,
        /// A `Metadata` property the XISF writer generates and the document does not state:
        /// named only by a document `Note` whose detail names its identifier.
        Generated(&'static str),
        /// `Subject::Setting(name)`.
        Setting(&'static str),
    }

    /// What a difference says of the item: whether the value stated is gone from the reread,
    /// or rereads in another form the table counts as the same statement. A `Note` names only
    /// the second; `NotWritten` and `Altered` only the first.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Loss {
        /// The value stated does not reread.
        Lost,
        /// The value rereads, stated otherwise: a range read back as the format's default it
        /// equals, cards the writer adds, keywords moved to another scope.
        Restated,
    }

    /// One difference between the planned document and the reread.
    #[derive(Clone, Debug)]
    pub struct Difference {
        pub loss: Loss,
        pub category: Category,
        pub address: Address,
        pub what: String,
    }

    /// Every public accessor of `Header`, and where the diff grades it. A test pins this list
    /// against the accessors `src/header.rs` defines, so an accessor added there fails until
    /// the comparator says what it does with it.
    pub const HEADER_ACCESSORS: [(&str, &str); 26] = [
        ("format", "the target; a reread is of the format written"),
        ("width", "channel layout"),
        ("height", "channel layout"),
        ("channels", "channel layout"),
        ("geometry", "channel layout"),
        ("sample_format", "samples"),
        ("bounds", "bounds"),
        ("scaling", "scaling"),
        (
            "row_order",
            "keywords: FITS ROWORDER is a keyword the reader reports",
        ),
        ("orientation", "other attributes"),
        ("offset", "other attributes"),
        ("color_space", "colour space"),
        ("pixel_storage", "channel layout"),
        ("image_id", "other attributes: id"),
        ("image_uuid", "other attributes: uuid"),
        ("image_type", "other attributes"),
        (
            "channel_index",
            "not metadata: the reader's channel selection",
        ),
        ("granularity", "not metadata: how the stored form is read"),
        (
            "decline_reason",
            "document: a declined position is a position not reread",
        ),
        ("keywords", "keywords, per scope"),
        ("keyword", "keywords: a lookup over the same list"),
        ("properties", "properties, per scope"),
        ("property", "properties: a lookup over the same list"),
        ("cfa", "CFA"),
        ("resolution", "other attributes"),
        ("display_function", "other attributes"),
    ];

    /// A name the FITS writer owns (§ Writing FITS → Writer-owned keywords): a card under one
    /// is the writer's, placed by its rules and rendered from the image, and a caller's copy is
    /// compared as the fact it states, never as text. `NAXISn` is matched by exact name, a
    /// positive counter with no leading zero, and `CONTINUE` only when it is not commentary.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Owned {
        Simple,
        Xtension,
        Bitpix,
        Naxis,
        NaxisN(usize),
        Pcount,
        Gcount,
        Extend,
        Bscale,
        Bzero,
        Inherit,
        Sum,
        End,
        Continue,
    }

    fn owned(name: &str, kind: ValueKind) -> Option<Owned> {
        Some(match name {
            "SIMPLE" => Owned::Simple,
            "XTENSION" => Owned::Xtension,
            "BITPIX" => Owned::Bitpix,
            "NAXIS" => Owned::Naxis,
            "PCOUNT" => Owned::Pcount,
            "GCOUNT" => Owned::Gcount,
            "EXTEND" => Owned::Extend,
            "BSCALE" => Owned::Bscale,
            "BZERO" => Owned::Bzero,
            "INHERIT" => Owned::Inherit,
            "CHECKSUM" | "DATASUM" => Owned::Sum,
            "END" => Owned::End,
            "CONTINUE" if kind != ValueKind::Commentary => Owned::Continue,
            name => {
                let digits = name.strip_prefix("NAXIS")?;
                let counter = (1..=3).contains(&digits.len())
                    && digits.bytes().all(|b| b.is_ascii_digit())
                    && !digits.starts_with('0');
                return counter.then(|| Owned::NaxisN(digits.parse().expect("digits")));
            }
        })
    }

    /// [`owned`] on a FITS target, which knows a keyword by its exact name.
    fn owned_card(k: &Keyword) -> Option<Owned> {
        owned(k.name(), k.value_kind())
    }

    /// An integer as §4.2.3 spells one: an optional sign and decimal digits.
    fn integer(text: &str) -> Option<i128> {
        let digits = text.strip_prefix(['+', '-']).unwrap_or(text);
        if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        text.parse().ok()
    }

    /// A real as §4.2.4 spells one, `D` exponent included; the integer spellings among them.
    fn real(text: &str) -> Option<f64> {
        let numeric = text
            .bytes()
            .all(|b| b.is_ascii_digit() || b"+-.eEdD".contains(&b));
        if !numeric || !text.bytes().any(|b| b.is_ascii_digit()) {
            return None;
        }
        text.replace(['d', 'D'], "E").parse().ok()
    }

    fn logical(text: &str) -> Option<bool> {
        match text {
            "T" => Some(true),
            "F" => Some(false),
            _ => None,
        }
    }

    /// What a reread HDU states, which a copy of a card the writer owns is judged against:
    /// what it holds, read from the reread image, never from the description.
    #[derive(Clone, Debug)]
    struct Facts {
        primary: bool,
        dataless: bool,
        /// The file has more than one HDU.
        several: bool,
        bitpix: i128,
        axes: Vec<u64>,
        pair: (f64, f64),
        /// The HDU carries `INHERIT = T`.
        inherit: bool,
    }

    impl Facts {
        /// A data-less primary HDU of a file of more than one HDU.
        fn dataless() -> Facts {
            Facts {
                primary: true,
                dataless: true,
                several: true,
                bitpix: 8,
                axes: Vec::new(),
                pair: (1.0, 0.0),
                inherit: false,
            }
        }

        /// The HDU a reread FITS image `image` came from.
        fn image(image: &ImageSpec, several: bool) -> Facts {
            let has = |name: &str| image.keywords().iter().any(|k| k.name() == name);
            let mut axes = vec![u64::from(image.width()), u64::from(image.height())];
            if image.channels() > 1 {
                axes.push(u64::from(image.channels()));
            }
            Facts {
                primary: has("SIMPLE"),
                dataless: false,
                several,
                bitpix: bitpix(image.sample_format()),
                axes,
                pair: pair(image.scaling()),
                inherit: image
                    .keywords()
                    .iter()
                    .find(|k| k.name() == "INHERIT")
                    .is_some_and(|k| k.value() == "T"),
            }
        }

        fn may_appear(&self, owned: Owned) -> bool {
            match owned {
                Owned::Simple | Owned::Extend => self.primary,
                Owned::Xtension | Owned::Pcount | Owned::Gcount => !self.primary,
                Owned::Bitpix | Owned::Naxis | Owned::Bscale | Owned::Bzero => true,
                Owned::NaxisN(n) => n <= self.axes.len(),
                Owned::Inherit => !self.primary && self.inherit,
                Owned::Sum | Owned::End | Owned::Continue => false,
            }
        }

        /// Whether a copy states the fact: a value of the type §4.4 gives the keyword, equal
        /// to what the HDU holds. A quoted value states no number and no logical.
        fn agrees(&self, owned: Owned, keyword: &Keyword) -> bool {
            if owned == Owned::Xtension {
                return keyword.value_kind() == ValueKind::CharacterString
                    && keyword.value().trim_ascii_end() == "IMAGE";
            }
            if keyword.value_kind() != ValueKind::Other {
                return false;
            }
            let text = keyword.value().trim_ascii();
            let is = |n: u64| integer(text) == Some(i128::from(n));
            match owned {
                Owned::Simple => logical(text) == Some(true),
                Owned::Bitpix if self.dataless => {
                    integer(text).is_some_and(|v| [8, 16, 32, 64, -32, -64].contains(&v))
                }
                Owned::Bitpix => integer(text) == Some(self.bitpix),
                Owned::Naxis => is(self.axes.len() as u64),
                Owned::NaxisN(n) => is(self.axes.get(n - 1).copied().unwrap_or(1)),
                Owned::Pcount => is(0),
                Owned::Gcount => is(1),
                Owned::Extend if self.several => logical(text) == Some(true),
                Owned::Extend => logical(text).is_some(),
                Owned::Bscale => real(text) == Some(self.pair.0),
                Owned::Bzero => real(text) == Some(self.pair.1),
                Owned::Inherit => logical(text) == Some(self.inherit),
                Owned::Xtension | Owned::Sum | Owned::End | Owned::Continue => false,
            }
        }
    }

    /// The `BITPIX` of a FITS sample type.
    fn bitpix(format: SampleFormat) -> i128 {
        match format {
            SampleFormat::U8 => 8,
            SampleFormat::I16 | SampleFormat::U16 => 16,
            SampleFormat::I32 | SampleFormat::U32 => 32,
            SampleFormat::I64 | SampleFormat::U64 => 64,
            SampleFormat::F32 => -32,
            _ => -64,
        }
    }

    /// A scaling as its pair, (1, 0) where none is reported.
    fn pair(scaling: Option<Scaling>) -> (f64, f64) {
        match scaling {
            Some(Scaling::Fits { bscale, bzero }) => (bscale, bzero),
            _ => (1.0, 0.0),
        }
    }

    /// A planned keyword and where it stands.
    struct Planned<'a> {
        scope: Option<usize>,
        position: usize,
        keyword: &'a Keyword,
    }

    fn listed(scope: Option<usize>, list: &[Keyword]) -> Vec<Planned<'_>> {
        list.iter()
            .enumerate()
            .map(|(position, keyword)| Planned {
                scope,
                position,
                keyword,
            })
            .collect()
    }

    /// The reader of [`read`], kept to fetch the property blocks its headers describe.
    type Rereader<'a> = Reader<astroframe::Seekable<Cursor<&'a [u8]>>>;

    /// Every position of `bytes`, read at `Limits::default()`: its header and samples, and the
    /// reader, which fetches what the headers describe.
    fn read(bytes: &[u8]) -> Result<(Vec<(Header, Native)>, Rereader<'_>), String> {
        let mut reader = Reader::seekable(Cursor::new(bytes)).map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        while reader.next_image().map_err(|e| e.to_string())? {
            let header = reader.current_header().map_err(|e| e.to_string())?;
            let samples = reader.read_samples().map_err(|e| e.to_string())?;
            out.push((header, Native::from(samples)));
        }
        Ok((out, reader))
    }

    /// Every property block `document` describes, fetched by the reader whose headers it was
    /// described from: a block-valued property compares by its bytes.
    fn fetch(reader: &mut Rereader<'_>, document: &mut Document) -> Result<(), String> {
        reader
            .read_property_blocks(document.properties_mut())
            .map_err(|e| e.to_string())?;
        for image in document.images_mut() {
            reader
                .read_property_blocks(image.properties_mut())
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    /// The differences between `planned`, the document a FITS plan states, and the file
    /// `bytes` it wrote, whose image `i` was supplied `written[i]` in the written format and
    /// planned as `reports[i]`.
    pub fn diff_fits(
        planned: &Document,
        reports: &[ImageReport],
        bytes: &[u8],
        written: &[Native],
    ) -> Vec<Difference> {
        diff(Format::Fits, planned, reports, bytes, written)
    }

    /// [`diff_fits`] for a unit an XISF plan wrote. The cells that differ are the XISF
    /// target's: a signed image under its Table 11 pair rereads unsigned with no scaling; the
    /// document keywords reread as the last keywords of every image, a keyword with no comment
    /// with an empty one; the `Metadata` properties as the document's, after the generated
    /// ones.
    pub fn diff_xisf(
        planned: &Document,
        reports: &[ImageReport],
        bytes: &[u8],
        written: &[Native],
    ) -> Vec<Difference> {
        diff(Format::Xisf, planned, reports, bytes, written)
    }

    fn diff(
        target: Format,
        planned: &Document,
        reports: &[ImageReport],
        bytes: &[u8],
        written: &[Native],
    ) -> Vec<Difference> {
        let mut out = Vec::new();
        let mut push = |loss, category, address, what: String| {
            out.push(Difference {
                loss,
                category,
                address,
                what,
            })
        };
        let (positions, mut reader) = match read(bytes) {
            Ok(read) => read,
            Err(error) => {
                push(
                    Loss::Lost,
                    Category::Document,
                    Address::Document,
                    format!("the reader refuses the file: {error}"),
                );
                return out;
            }
        };
        let mut reread = Document::new();
        for (i, (header, _)) in positions.iter().enumerate() {
            if header.format() != target {
                push(
                    Loss::Lost,
                    Category::Document,
                    Address::Document,
                    format!("position {i} rereads as {:?}", header.format()),
                );
                return out;
            }
            if let Err(error) = reread.push_header(header) {
                push(
                    Loss::Lost,
                    Category::Document,
                    Address::Document,
                    format!("position {i} does not describe: {error}"),
                );
                return out;
            }
        }
        if let Err(error) = fetch(&mut reader, &mut reread) {
            push(
                Loss::Lost,
                Category::Properties,
                Address::Document,
                format!("a property block does not fetch: {error}"),
            );
        }
        if positions.len() != planned.images().len() {
            push(
                Loss::Lost,
                Category::Document,
                Address::Document,
                format!(
                    "{} images reread, {} planned",
                    positions.len(),
                    planned.images().len()
                ),
            );
        }
        let images = planned.images().iter().zip(reports).zip(&positions);
        for (i, ((spec, report), (header, samples))) in images.enumerate() {
            let written = written.get(i);
            image(target, i, spec, report, header, samples, written, &mut push);
        }
        match target {
            Format::Fits => keywords(planned, &reread, &mut push),
            _ => xisf_keywords(planned, reports, &reread, &names(bytes), &mut push),
        }
        properties(None, planned.properties(), reread.properties(), &mut push);
        // A copy of a generated property is not written, and the writer's own takes its place,
        // which the generated rule below grades: it puts no stated property in `Metadata`.
        let stated = |p: &Property| !GENERATED.contains(&p.id());
        let both = planned.properties().iter().any(stated)
            && planned.images().iter().any(|s| !s.properties().is_empty());
        if target == Format::Xisf && both {
            // The reader merges the two scopes in element order, and the writer puts
            // `Metadata` first: each scope rereads equal, the merged list in that order.
            push(
                Loss::Restated,
                Category::Properties,
                Address::Document,
                "the merged properties reread with the document's first".to_owned(),
            );
        }
        if target == Format::Xisf {
            // The writer generates its `XISF:` properties ahead of the document's, and each
            // one the document does not state is a statement the writer originates: a
            // difference of its own, which only a `Note` about that identifier names.
            let stated = |id: &str| planned.properties().iter().any(|p| p.id() == id);
            for p in reread.properties() {
                let Some(&id) = GENERATED.iter().find(|id| **id == p.id()) else {
                    continue;
                };
                if !stated(id) {
                    push(
                        Loss::Restated,
                        Category::Properties,
                        Address::Generated(id),
                        format!("the reread holds the generated {id}"),
                    );
                }
            }
        }
        for (i, (p, q)) in planned.images().iter().zip(reread.images()).enumerate() {
            properties(Some(i), p.properties(), q.properties(), &mut push);
        }
        out
    }

    /// Every category of one image but its keywords and properties.
    #[allow(clippy::too_many_arguments)]
    fn image(
        target: Format,
        i: usize,
        spec: &ImageSpec,
        report: &ImageReport,
        header: &Header,
        samples: &Native,
        written: Option<&Native>,
        push: &mut impl FnMut(Loss, Category, Address, String),
    ) {
        // Samples: § Sample encoding's round-trip statement, the flip in integer arithmetic.
        if header.sample_format() != Some(report.stored_format()) {
            push(
                Loss::Lost,
                Category::Samples,
                Address::Samples(i),
                format!(
                    "image {i} rereads as {:?}, planned stored as {:?}",
                    header.sample_format(),
                    report.stored_format()
                ),
            );
        } else if let Some(written) = written.filter(|w| w.format() != report.written_format()) {
            // Samples a converter replaced: the caller supplied others than the written ones,
            // a difference only the `Converted` finding on the samples can name.
            push(
                Loss::Lost,
                Category::Samples,
                Address::Samples(i),
                format!(
                    "image {i} was supplied as {:?} and written as {:?}",
                    written.format(),
                    report.written_format()
                ),
            );
        } else if let Some(written) = written {
            let want = if report.unsigned_offset() {
                written.flipped()
            } else {
                written.clone()
            };
            if *samples != want {
                push(
                    Loss::Lost,
                    Category::Samples,
                    Address::Samples(i),
                    format!("image {i}'s samples reread otherwise"),
                );
            }
        }
        // Scaling: the stated pair by its bits, absent and (1, 0) one statement, and the
        // Table 11 pair under the flip.
        let stated = match spec.scaling() {
            Some(Scaling::Fits { bscale, bzero }) => (bscale, bzero),
            _ => (1.0, 0.0),
        };
        let want = if report.unsigned_offset() && target == Format::Fits {
            // 2^(bits - 1), exact in an `f64` for every stored width.
            let bits = report.stored_format().bytes() * 8;
            (1.0, (1u64 << (bits - 1)) as f64)
        } else if report.unsigned_offset() {
            // XISF stores the flipped samples unsigned, which is the Table 11 pair's meaning.
            (1.0, 0.0)
        } else {
            stated
        };
        let got = match header.scaling() {
            Some(Scaling::Fits { bscale, bzero }) => (bscale, bzero),
            _ => (1.0, 0.0),
        };
        if (got.0.to_bits(), got.1.to_bits()) != (want.0.to_bits(), want.1.to_bits()) {
            push(
                Loss::Lost,
                Category::Scaling,
                Address::Samples(i),
                format!("image {i} rereads the pair {got:?}, planned {want:?}"),
            );
        }
        // Bounds: the stated range as the same two `f64`s, `Declared`; the format's default,
        // or none, when none was stated.
        let equal = |a: &SampleRange, b: &SampleRange| {
            a.lo().to_bits() == b.lo().to_bits() && a.hi().to_bits() == b.hi().to_bits()
        };
        let bounds = match (spec.bounds, header.bounds()) {
            (Some(stated), Bounds::Declared(got)) if equal(&stated, got) => None,
            (Some(stated), Bounds::FormatDefault(got)) if equal(&stated, got) => {
                Some(Loss::Restated)
            }
            (None, Bounds::FormatDefault(_))
            | (None, Bounds::Unavailable(BoundsUnavailable::NoFormatDefault)) => None,
            // XISF requires a float image's range (§11.5.1), and the reader names one omitted
            // as declared unusably: the absence the caller stated, under `Lenient`.
            (None, Bounds::Unavailable(BoundsUnavailable::InvalidDeclared))
                if target == Format::Xisf
                    && matches!(spec.sample_format(), SampleFormat::F32 | SampleFormat::F64) =>
            {
                None
            }
            _ => Some(Loss::Lost),
        };
        if let Some(loss) = bounds {
            push(
                loss,
                Category::Bounds,
                Address::Attribute(i, "bounds"),
                format!(
                    "image {i} rereads bounds {:?}, planned {:?}",
                    header.bounds(),
                    spec.bounds
                ),
            );
        }
        // Colour space: `Gray` on one channel is what no statement means.
        let channels = spec.channels();
        let colour = |c: Option<ColorSpace>| match c {
            Some(ColorSpace::Gray) if channels == 1 => None,
            other => other,
        };
        // On XISF none stated is the default, `Gray`, which on several channels reads the later
        // ones as alpha: the statement restated, which a `Note` names.
        let defaulted = target == Format::Xisf
            && spec.color_space.is_none()
            && header.color_space() == Some(ColorSpace::Gray);
        if defaulted && channels > 1 {
            push(
                Loss::Restated,
                Category::ColorSpace,
                Address::Attribute(i, "color_space"),
                format!("image {i} rereads the default colour space on {channels} channels"),
            );
        } else if colour(spec.color_space) != colour(header.color_space()) && !defaulted {
            push(
                Loss::Lost,
                Category::ColorSpace,
                Address::Attribute(i, "color_space"),
                format!(
                    "image {i} rereads colour space {:?}, planned {:?}",
                    header.color_space(),
                    spec.color_space
                ),
            );
        }
        // Channel layout: the geometry exactly, and `Planar` is what no statement means.
        let geometry = header.geometry().map(|g| (g.width, g.height, g.channels));
        if geometry != Some((spec.width(), spec.height(), channels)) {
            push(
                Loss::Lost,
                Category::ChannelLayout,
                Address::Samples(i),
                format!("image {i} rereads the geometry {geometry:?}"),
            );
        }
        let storage = |s: Option<PixelStorage>| s.unwrap_or(PixelStorage::Planar);
        if storage(spec.pixel_storage) != storage(header.pixel_storage()) {
            push(
                Loss::Lost,
                Category::ChannelLayout,
                Address::Attribute(i, "pixel_storage"),
                format!(
                    "image {i} rereads pixel storage {:?}, planned {:?}",
                    header.pixel_storage(),
                    spec.pixel_storage
                ),
            );
        }
        // CFA: the same pattern, width, height and name.
        let cfa = |c: Option<&astroframe::Cfa>| {
            c.map(|c| {
                (
                    c.pattern().to_owned(),
                    c.width(),
                    c.height(),
                    c.name().map(str::to_owned),
                )
            })
        };
        if cfa(spec.cfa.as_ref()) != cfa(header.cfa()) {
            push(
                Loss::Lost,
                Category::Cfa,
                Address::Attribute(i, "cfa"),
                format!("image {i} rereads the CFA {:?}", header.cfa()),
            );
        }
        // Other attributes: each accessor's value, floats by bit pattern; a value equal bit
        // for bit to the XISF default is what no statement means.
        let mut other = |name: &'static str, same: bool| {
            if !same {
                push(
                    Loss::Lost,
                    Category::OtherAttributes,
                    Address::Attribute(i, name),
                    format!("image {i} rereads its {name} otherwise"),
                );
            }
        };
        let offset = |o: Option<f64>| o.unwrap_or(0.0).to_bits();
        other("offset", offset(spec.offset) == offset(header.offset()));
        let orientation = |o: Option<&Orientation>| o.cloned().unwrap_or(Orientation::Identity);
        other(
            "orientation",
            orientation(spec.orientation.as_ref()) == orientation(header.orientation()),
        );
        other(
            "image_type",
            spec.image_type.as_ref() == header.image_type(),
        );
        other("id", spec.id.as_deref() == header.image_id());
        other("uuid", spec.uuid.as_deref() == header.image_uuid());
        let resolution = |r: Option<&Resolution>| {
            let r = r.cloned().unwrap_or_default();
            (
                r.horizontal().to_bits(),
                r.vertical().to_bits(),
                format!("{:?}", r.unit()),
            )
        };
        other(
            "resolution",
            resolution(spec.resolution.as_ref()) == resolution(header.resolution()),
        );
        let display = |d: Option<DisplayFunction>| {
            let d = d.unwrap_or_default();
            [
                d.midtones(),
                d.shadows(),
                d.highlights(),
                d.low_range(),
                d.high_range(),
            ]
            .map(|c| [c.red_gray, c.green, c.blue, c.lightness].map(f64::to_bits))
        };
        other(
            "display_function",
            display(spec.display_function) == display(header.display_function()),
        );
    }

    /// The keywords, scope by scope: those the writer does not own as the same tuples in
    /// order, duplicates included; a copy of an owned card as the fact it states; the cards
    /// the writer originates that restate the description as no difference.
    fn keywords(
        planned: &Document,
        reread: &Document,
        push: &mut impl FnMut(Loss, Category, Address, String),
    ) {
        let document = planned.keywords();
        // A data-less primary holds the document keywords, and the reread has them as its
        // document scope. Without one they are the first image's, after its own: the reading
        // `FitsLayout::PrimaryImage` gives them, which its document `Note` names.
        let in_primary = !reread.keywords().is_empty() || document.is_empty();
        if !in_primary {
            push(
                Loss::Restated,
                Category::Keywords,
                Address::Document,
                "the document keywords reread as the first image's".to_owned(),
            );
        } else if document.is_empty() && !reread.keywords().is_empty() {
            push(
                Loss::Restated,
                Category::Document,
                Address::Document,
                "the reread holds a data-less primary the document does not state".to_owned(),
            );
        }
        let hdus = reread.images().len() + usize::from(!reread.keywords().is_empty());
        let several = hdus > 1;
        // (scope, the planned keywords, the reread's, the facts its owned cards are held to)
        type Scope<'a> = (Option<usize>, Vec<Planned<'a>>, &'a [Keyword], Facts);
        let mut scopes: Vec<Scope<'_>> = Vec::new();
        if in_primary {
            let got = reread.keywords();
            scopes.push((None, listed(None, document), got, Facts::dataless()));
        }
        for (i, spec) in planned.images().iter().enumerate() {
            let mut list = listed(Some(i), spec.keywords());
            if i == 0 && !in_primary {
                list.extend(listed(None, document));
            }
            let Some(image) = reread.images().get(i) else {
                continue;
            };
            scopes.push((
                Some(i),
                list,
                image.keywords(),
                Facts::image(image, several),
            ));
        }
        let mut sums = false;
        for (scope, list, got, facts) in scopes {
            compare(scope, &list, got, &facts, &mut sums, push);
        }
        if sums {
            push(
                Loss::Restated,
                Category::Keywords,
                Address::Setting("fits_checksum"),
                "the reread holds CHECKSUM and DATASUM cards the document does not".to_owned(),
            );
        }
    }

    /// The keywords of an XISF reread: each image's own, then the document's, as the same
    /// tuples in order, a keyword with no comment rereading with an empty one; nothing at the
    /// document scope. The copies of FITS cards an XISF unit holds as text are tuples like any
    /// other. Those the writer judges are compared as the fact each states: a document keyword
    /// under a name the FITS writer owns against a data-less primary, which the unit does not
    /// have, and a `BSCALE` or `BZERO` beside flipped samples against the pair the reread's
    /// unsigned type stands for. `CHECKSUM`, `DATASUM`, a valued `CONTINUE` and a `BLANK`
    /// beside flipped samples are never text here.
    /// The `name` attribute of each `FITSKeyword` under each `Image` of the XISF unit `bytes`,
    /// in order; `None` where the header does not parse.
    fn names(bytes: &[u8]) -> Option<Vec<Vec<String>>> {
        let length = u32::from_le_bytes(bytes.get(8..12)?.try_into().ok()?) as usize;
        let text = std::str::from_utf8(bytes.get(16..16 + length)?).ok()?;
        let tree = roxmltree::Document::parse(text).ok()?;
        let images = tree
            .root_element()
            .children()
            .filter(|n| n.has_tag_name((NAMESPACE, "Image")))
            .map(|image| {
                image
                    .children()
                    .filter(|n| n.has_tag_name((NAMESPACE, "FITSKeyword")))
                    .map(|k| k.attribute("name").unwrap_or_default().to_owned())
                    .collect()
            })
            .collect();
        Some(images)
    }

    const NAMESPACE: &str = "http://www.pixinsight.com/xisf";

    /// The reread record of each planned keyword of one image, by the `FITSKeyword` it was
    /// written as: `None` for one written as none. The writer writes a keyword's `name` as
    /// given, where the reader trims it, so the elements' names are a subsequence of the
    /// planned names; of the alignments that make them one, the one under which the most
    /// planned tuples reread unchanged, which settles a name stated more than once. `None`
    /// where no alignment exists or the reread holds another count of records.
    fn by_element(
        list: &[Planned<'_>],
        elements: &[String],
        rest: &[Tuple],
    ) -> Option<Vec<Option<usize>>> {
        if elements.len() != rest.len() {
            return None;
        }
        let (n, m) = (list.len(), elements.len());
        // best[i * (m + 1) + j]: the most unchanged tuples aligning list[i..] with
        // elements[j..], every element taken; `None` where they cannot be aligned.
        let mut best = vec![None; (n + 1) * (m + 1)];
        best[n * (m + 1) + m] = Some(0usize);
        for i in (0..n).rev() {
            for j in (0..=m).rev() {
                let skip = best[(i + 1) * (m + 1) + j];
                let take = (j < m && elements[j] == list[i].keyword.name())
                    .then(|| best[(i + 1) * (m + 1) + j + 1])
                    .flatten()
                    .map(|b| b + usize::from(xisf_tuples([list[i].keyword])[0] == rest[j]));
                best[i * (m + 1) + j] = skip.max(take);
            }
        }
        best[0]?;
        let mut out = Vec::with_capacity(n);
        let mut j = 0;
        for i in 0..n {
            let skip = best[(i + 1) * (m + 1) + j];
            let take = (j < m && elements[j] == list[i].keyword.name())
                .then(|| best[(i + 1) * (m + 1) + j + 1])
                .flatten()
                .map(|b| b + usize::from(xisf_tuples([list[i].keyword])[0] == rest[j]));
            if take.is_some() && take >= skip {
                out.push(Some(j));
                j += 1;
            } else {
                out.push(None);
            }
        }
        Some(out)
    }

    fn xisf_keywords(
        planned: &Document,
        reports: &[ImageReport],
        reread: &Document,
        names: &Option<Vec<Vec<String>>>,
        push: &mut impl FnMut(Loss, Category, Address, String),
    ) {
        let document = planned.keywords();
        if !document.is_empty() {
            push(
                Loss::Restated,
                Category::Keywords,
                Address::Document,
                "the document keywords reread under every image".to_owned(),
            );
        }
        let uncommented = document
            .iter()
            .chain(planned.images().iter().flat_map(|s| s.keywords()))
            .any(|k| k.comment().is_none());
        if uncommented {
            push(
                Loss::Restated,
                Category::Keywords,
                Address::Document,
                "keywords with no comment reread with an empty one".to_owned(),
            );
        }
        if !reread.keywords().is_empty() {
            push(
                Loss::Lost,
                Category::Keywords,
                Address::Extra(None),
                "an XISF reread holds document keywords".to_owned(),
            );
        }
        for (i, spec) in planned.images().iter().enumerate() {
            let mut list = listed(Some(i), spec.keywords());
            list.extend(listed(None, document));
            let got = reread.images().get(i).map_or(&[][..], |q| q.keywords());
            let flip = reports
                .get(i)
                .filter(|r| r.unsigned_offset())
                .map(|r| Facts {
                    pair: (1.0, (1u64 << (r.stored_format().bytes() * 8 - 1)) as f64),
                    ..Facts::dataless()
                });
            let rest = xisf_tuples(got);
            // Matched by content alone, an altered keyword that rereads as a later one's tuple
            // would take that keyword's record; the elements say which record is whose.
            let aligned = names
                .as_ref()
                .and_then(|n| n.get(i))
                .and_then(|elements| by_element(&list, elements, &rest));
            let mut at = 0;
            let mut extra = 0;
            for (n, p) in list.iter().enumerate() {
                let k = p.keyword;
                let as_fact = |facts: &Facts, o| match facts.agrees(o, k) {
                    true => Loss::Restated,
                    false => Loss::Lost,
                };
                // The XISF reader reports a name trimmed, and the writer judges it as reported.
                let judged = match (owned(k.name().trim_ascii(), k.value_kind()), p.scope) {
                    (Some(Owned::Sum), _) => Some(Loss::Restated),
                    (Some(Owned::Continue), _) => Some(Loss::Lost),
                    (Some(Owned::End), _) => None,
                    (Some(o), None) => Some(as_fact(&Facts::dataless(), o)),
                    (Some(o @ (Owned::Bscale | Owned::Bzero)), Some(_)) => {
                        flip.as_ref().map(|f| as_fact(f, o))
                    }
                    (None, Some(_)) if flip.is_some() && k.name().trim_ascii() == "BLANK" => {
                        Some(Loss::Lost)
                    }
                    _ => None,
                };
                if let Some(loss) = judged {
                    // A document keyword is judged once, on the first image.
                    if p.scope.is_some() || i == 0 {
                        push(
                            loss,
                            Category::Keywords,
                            Address::Keyword(p.scope, p.position),
                            format!("the copy {:?} is not text on this target", tuple(k)),
                        );
                    }
                    continue;
                }
                let want = xisf_tuples([k]).remove(0);
                if let Some(aligned) = &aligned {
                    let what = match aligned[n] {
                        Some(j) if rest[j] == want => continue,
                        Some(j) => format!("{want:?} rereads as {:?} on image {i}", rest[j]),
                        None => format!("{want:?} is not written on image {i}"),
                    };
                    push(
                        Loss::Lost,
                        Category::Keywords,
                        Address::Keyword(p.scope, p.position),
                        what,
                    );
                    continue;
                }
                match rest[at..].iter().position(|t| *t == want) {
                    Some(k) => {
                        extra += k;
                        at += k + 1;
                    }
                    None => push(
                        Loss::Lost,
                        Category::Keywords,
                        Address::Keyword(p.scope, p.position),
                        format!("{want:?} does not reread on image {i}"),
                    ),
                }
            }
            if aligned.is_none() {
                extra += rest.len() - at;
            }
            if extra > 0 {
                push(
                    Loss::Lost,
                    Category::Keywords,
                    Address::Extra(Some(i)),
                    format!("{extra} reread keywords of image {i} are not as planned"),
                );
            }
        }
    }

    /// One reread scope against the planned keywords that land in it: those the writer does
    /// not own as tuples in order; each copy of an owned card as the fact it states, held
    /// against the HDU the reread shows. The first agreeing copy of a name that may appear in
    /// the HDU is its card, compared as text and comment; any other agreeing copy is restated
    /// by the card, or by its absence where that is what it means; a copy that states another
    /// fact is lost. A document keyword with no data-less primary to hold it is judged against
    /// one, as the plan judges it.
    fn compare(
        scope: Option<usize>,
        list: &[Planned<'_>],
        got: &[Keyword],
        facts: &Facts,
        sums: &mut bool,
        push: &mut impl FnMut(Loss, Category, Address, String),
    ) {
        let rest: Vec<Tuple> = got
            .iter()
            .filter(|k| owned_card(k).is_none())
            .map(tuple)
            .collect();
        let mut at = 0;
        let mut extra = 0;
        for p in list.iter().filter(|p| owned_card(p.keyword).is_none()) {
            let want = tuple(p.keyword);
            match rest[at..].iter().position(|t| *t == want) {
                Some(k) => {
                    extra += k;
                    at += k + 1;
                }
                None => push(
                    Loss::Lost,
                    Category::Keywords,
                    Address::Keyword(p.scope, p.position),
                    format!("{want:?} does not reread"),
                ),
            }
        }
        extra += rest.len() - at;
        if extra > 0 {
            push(
                Loss::Lost,
                Category::Keywords,
                Address::Extra(scope),
                format!("{extra} reread keywords of scope {scope:?} are not as planned"),
            );
        }
        let mut carded: Vec<&str> = Vec::new();
        for p in list {
            let k = p.keyword;
            let Some(o) = owned_card(k) else {
                continue;
            };
            let name = k.name();
            let card = got.iter().find(|g| g.name() == name);
            let fact = |facts: &Facts| match facts.agrees(o, k) {
                true => Some(Loss::Restated),
                false => Some(Loss::Lost),
            };
            let loss = match o {
                Owned::Sum if card.is_some_and(|g| tuple(g) == tuple(k)) => None,
                Owned::Sum => Some(Loss::Restated),
                Owned::End | Owned::Continue => Some(Loss::Lost),
                _ if p.scope.is_none() && scope.is_some() => fact(&Facts::dataless()),
                _ if !facts.agrees(o, k) => Some(Loss::Lost),
                _ if !facts.may_appear(o) || carded.contains(&name) => Some(Loss::Restated),
                _ => {
                    carded.push(name);
                    match card {
                        Some(g) if tuple(g) == tuple(k) => None,
                        // The writer's spelling of the same value, with the copy's comment.
                        Some(g) if g.comment() == k.comment() => Some(Loss::Restated),
                        _ => Some(Loss::Lost),
                    }
                }
            };
            if let Some(loss) = loss {
                push(
                    loss,
                    Category::Keywords,
                    Address::Keyword(p.scope, p.position),
                    format!("the copy {:?} is judged as its fact: {loss:?}", tuple(k)),
                );
            }
        }
        let stated = |name: &str| list.iter().any(|p| p.keyword.name() == name);
        if got
            .iter()
            .any(|g| matches!(g.name(), "CHECKSUM" | "DATASUM") && !stated(g.name()))
        {
            *sums = true;
        }
    }

    /// The `Metadata` properties an XISF writer generates (§11.4), whose copies describe how a
    /// source was encoded.
    const GENERATED: [&str; 10] = [
        "XISF:CreationTime",
        "XISF:CreatorApplication",
        "XISF:CreatorModule",
        "XISF:CreatorOS",
        "XISF:CompressionCodecs",
        "XISF:CompressionLevel",
        "XISF:ChecksumAlgorithms",
        "XISF:BlockAlignmentSize",
        "XISF:MaxInlineBlockSize",
        "XISF:OutputHints",
    ];

    /// A property as the reread compares it: (id, type, value, format, comment), the type as
    /// [`PropertyType::classify`] reads its name, and a block value by its bytes, dimensions
    /// and byte order: the property-blocks design's lossless copy.
    fn property(p: &Property) -> String {
        let value = match p.value() {
            PropertyValue::Text(text) => format!("text {text:?}"),
            PropertyValue::Bytes(b) => {
                format!(
                    "bytes {:?} {:?} {:?}",
                    b.as_slice(),
                    b.dimensions(),
                    b.byte_order()
                )
            }
            other => format!("{other:?}"),
        };
        format!(
            "{} {:?} {value} {:?} {:?}",
            p.id(),
            PropertyType::classify(p.property_type().as_str()),
            p.format(),
            p.comment()
        )
    }

    /// One scope's properties, in order: each planned one rereads as the same tuple, and the
    /// reread holds nothing else but, at the document scope of an XISF unit, the properties
    /// the writer generates.
    fn properties(
        scope: Option<usize>,
        planned: &[Property],
        got: &[Property],
        push: &mut impl FnMut(Loss, Category, Address, String),
    ) {
        let generated = |p: &Property| scope.is_none() && GENERATED.contains(&p.id());
        let rest: Vec<String> = got.iter().map(property).collect();
        let mut at = 0;
        let mut extra = 0;
        for (position, p) in planned.iter().enumerate() {
            let want = property(p);
            // A copy of a property an XISF writer generates states a fact about the source's
            // header and encoder, which the output does not have: compared as that fact, it is
            // restated whatever the reread holds under its identifier.
            let loss = match generated(p) {
                true => Loss::Restated,
                false => Loss::Lost,
            };
            match rest[at..].iter().position(|g| *g == want) {
                Some(k) => {
                    extra += got[at..at + k].iter().filter(|g| !generated(g)).count();
                    at += k + 1;
                }
                None => push(
                    loss,
                    Category::Properties,
                    Address::Property(scope, position),
                    format!("{want} does not reread"),
                ),
            }
        }
        extra += got[at..].iter().filter(|g| !generated(g)).count();
        if extra > 0 {
            push(
                Loss::Lost,
                Category::Properties,
                Address::ExtraProperties(scope),
                format!("{extra} reread properties of scope {scope:?} are not as planned"),
            );
        }
    }
}
