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
