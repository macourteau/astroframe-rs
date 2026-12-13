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
//!   crate ([`Native::flipped`]).
//! - **Keywords**: the ordered sequence of (name, value text, `ValueKind`, comment),
//!   duplicates included ([`Tuple`]).
//! - **A FITS scaling pair**: the two `f64`s by their bits ([`fits_pair`]).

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
        ImageReport, ImageSpec, Keyword, Orientation, PixelStorage, Property, PropertyValue,
        Reader, Resolution, SampleFormat, SampleRange, Scaling,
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
        /// `Subject::Document`, on no image.
        Document,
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

    /// The names the FITS writer owns: a card under one is the writer's, placed by its rules
    /// and rendered from the image (a carried `INHERIT` directly after the mandatory cards), and
    /// a caller's copy is judged as the fact it states, wherever it stood.
    fn owned(name: &str) -> bool {
        matches!(
            name,
            "SIMPLE"
                | "INHERIT"
                | "XTENSION"
                | "BITPIX"
                | "NAXIS"
                | "PCOUNT"
                | "GCOUNT"
                | "EXTEND"
                | "BSCALE"
                | "BZERO"
                | "CHECKSUM"
                | "DATASUM"
                | "END"
        ) || name
            .strip_prefix("NAXIS")
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    }

    /// Whether two values of a card the writer owns state the same fact: the same text, or the
    /// same number.
    fn same_fact(a: &str, b: &str) -> bool {
        let (a, b) = (a.trim(), b.trim());
        a == b || matches!((a.parse::<f64>(), b.parse::<f64>()), (Ok(x), Ok(y)) if x == y)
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

    /// Every position of `bytes`, read at `Limits::default()`: its header and samples.
    fn read(bytes: &[u8]) -> Result<Vec<(Header, Native)>, String> {
        let mut reader = Reader::seekable(Cursor::new(bytes)).map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        while reader.next_image().map_err(|e| e.to_string())? {
            let header = reader.current_header().map_err(|e| e.to_string())?;
            let samples = reader.read_samples().map_err(|e| e.to_string())?;
            out.push((header, Native::from(samples)));
        }
        Ok(out)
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
        let positions = match read(bytes) {
            Ok(positions) => positions,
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
            _ => xisf_keywords(planned, &reread, &mut push),
        }
        properties(None, planned.properties(), reread.properties(), &mut push);
        if target == Format::Xisf {
            // The writer generates its `XISF:` properties ahead of the document's.
            let stated = |id: &str| planned.properties().iter().any(|p| p.id() == id);
            let generated = reread
                .properties()
                .iter()
                .filter(|p| p.id().starts_with("XISF:Creat") && !stated(p.id()))
                .count();
            if generated > 0 {
                push(
                    Loss::Restated,
                    Category::Properties,
                    Address::Document,
                    format!("the reread holds {generated} generated Metadata properties"),
                );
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
        if colour(spec.color_space) != colour(header.color_space()) {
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
        let mut scopes: Vec<(Option<usize>, Vec<Planned<'_>>, &[Keyword])> = Vec::new();
        if in_primary {
            scopes.push((None, listed(None, document), reread.keywords()));
        }
        for (i, spec) in planned.images().iter().enumerate() {
            let mut list = listed(Some(i), spec.keywords());
            if i == 0 && !in_primary {
                list.extend(listed(None, document));
            }
            let got = reread.images().get(i).map_or(&[][..], |q| q.keywords());
            scopes.push((Some(i), list, got));
        }
        let mut sums = false;
        for (scope, list, got) in scopes {
            compare(scope, &list, got, &mut sums, push);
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
    /// document scope.
    fn xisf_keywords(
        planned: &Document,
        reread: &Document,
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
            let rest = xisf_tuples(got);
            let mut at = 0;
            let mut extra = 0;
            for p in &list {
                let want = xisf_tuples([p.keyword]).remove(0);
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
            extra += rest.len() - at;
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

    /// One reread scope against the planned keywords that land in it.
    fn compare(
        scope: Option<usize>,
        list: &[Planned<'_>],
        got: &[Keyword],
        sums: &mut bool,
        push: &mut impl FnMut(Loss, Category, Address, String),
    ) {
        let rest: Vec<Tuple> = got.iter().filter(|k| !owned(k.name())).map(tuple).collect();
        let mut at = 0;
        let mut extra = 0;
        for p in list.iter().filter(|p| !owned(p.keyword.name())) {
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
        for p in list.iter().filter(|p| owned(p.keyword.name())) {
            let k = p.keyword;
            let rereads = got.iter().any(|g| {
                g.name() == k.name()
                    && same_fact(g.value(), k.value())
                    && g.comment() == k.comment()
            });
            if !rereads {
                push(
                    Loss::Lost,
                    Category::Keywords,
                    Address::Keyword(p.scope, p.position),
                    format!("the copy {:?} does not reread as its fact", tuple(k)),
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

    /// A property as the reread compares it: (id, type, value, format, comment), a block value
    /// by its bytes, dimensions and byte order.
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
            p.property_type(),
            p.format(),
            p.comment()
        )
    }

    /// One scope's properties, in order.
    fn properties(
        scope: Option<usize>,
        planned: &[Property],
        got: &[Property],
        push: &mut impl FnMut(Loss, Category, Address, String),
    ) {
        let got: Vec<String> = got.iter().map(property).collect();
        let mut at = 0;
        for (position, p) in planned.iter().enumerate() {
            let want = property(p);
            // A copy of a property an XISF writer generates states a fact about the source's
            // header and encoder, which the output does not have: compared as that fact, it is
            // restated whatever the reread holds under its identifier.
            let loss = if scope.is_none() && GENERATED.contains(&p.id()) {
                Loss::Restated
            } else {
                Loss::Lost
            };
            match got[at..].iter().position(|g| *g == want) {
                Some(k) => at += k + 1,
                None => push(
                    loss,
                    Category::Properties,
                    Address::Property(scope, position),
                    format!("{want} does not reread"),
                ),
            }
        }
    }
}
