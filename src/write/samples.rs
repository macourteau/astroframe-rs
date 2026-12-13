//! Stored-order bytes: a run of native samples as the target stores them.
//!
//! The byte order and the sign-bit flip are one pass over the samples (§ Streaming and memory).
//! The flip is the one of FITS 4.0 §4.4.2.5, footnote 9: the most significant bit of each
//! sample is inverted, with no add or subtract, so it is exact for every value of every width.

use crate::metadata::ByteOrder;
use crate::samples::SampleSlice;

/// Writes the stored bytes of `run` into `out`, which is exactly `run.len()` samples wide at
/// the run's width: each sample with its most significant bit inverted when `flip`, then its
/// bytes in `order`. Floating-point samples are never flipped and keep every bit.
pub(super) fn store(run: SampleSlice<'_>, flip: bool, order: ByteOrder, out: &mut [u8]) {
    // One loop per width, the flip a mask that is zero when it is off.
    macro_rules! words {
        ($v:expr, $mask:expr) => {{
            let mask = if flip { $mask } else { 0 };
            let width = size_of_val(&mask);
            for (sample, bytes) in $v.iter().zip(out.chunks_exact_mut(width)) {
                let word = *sample ^ mask;
                match order {
                    ByteOrder::Big => bytes.copy_from_slice(&word.to_be_bytes()),
                    ByteOrder::Little => bytes.copy_from_slice(&word.to_le_bytes()),
                }
            }
        }};
    }
    macro_rules! floats {
        ($v:expr, $width:expr) => {{
            for (sample, bytes) in $v.iter().zip(out.chunks_exact_mut($width)) {
                let word = sample.to_bits();
                match order {
                    ByteOrder::Big => bytes.copy_from_slice(&word.to_be_bytes()),
                    ByteOrder::Little => bytes.copy_from_slice(&word.to_le_bytes()),
                }
            }
        }};
    }
    match run {
        SampleSlice::U8(v) => words!(v, 0x80u8),
        SampleSlice::U16(v) => words!(v, 0x8000u16),
        SampleSlice::U32(v) => words!(v, 0x8000_0000u32),
        SampleSlice::U64(v) => words!(v, 0x8000_0000_0000_0000u64),
        SampleSlice::I16(v) => words!(v, i16::MIN),
        SampleSlice::I32(v) => words!(v, i32::MIN),
        SampleSlice::I64(v) => words!(v, i64::MIN),
        SampleSlice::F32(v) => floats!(v, 4),
        SampleSlice::F64(v) => floats!(v, 8),
    }
}

/// Samples `from` to `to` of `run`; the caller has checked both against its length.
pub(super) fn part(run: SampleSlice<'_>, from: usize, to: usize) -> SampleSlice<'_> {
    let range = from..to;
    match run {
        SampleSlice::U8(v) => SampleSlice::U8(v.get(range).unwrap_or_default()),
        SampleSlice::U16(v) => SampleSlice::U16(v.get(range).unwrap_or_default()),
        SampleSlice::U32(v) => SampleSlice::U32(v.get(range).unwrap_or_default()),
        SampleSlice::U64(v) => SampleSlice::U64(v.get(range).unwrap_or_default()),
        SampleSlice::I16(v) => SampleSlice::I16(v.get(range).unwrap_or_default()),
        SampleSlice::I32(v) => SampleSlice::I32(v.get(range).unwrap_or_default()),
        SampleSlice::I64(v) => SampleSlice::I64(v.get(range).unwrap_or_default()),
        SampleSlice::F32(v) => SampleSlice::F32(v.get(range).unwrap_or_default()),
        SampleSlice::F64(v) => SampleSlice::F64(v.get(range).unwrap_or_default()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stored(run: SampleSlice<'_>, flip: bool, order: ByteOrder) -> Vec<u8> {
        let mut out = vec![0; run.len() * run.format().bytes() as usize];
        store(run, flip, order, &mut out);
        out
    }

    /// The flip inverts the top bit and nothing else, for every 16-bit value: 0 is stored as
    /// -32768, 32768 as 0, 65535 as 32767.
    #[test]
    fn the_flip_is_the_sign_bit_for_every_16_bit_value() {
        let all: Vec<u16> = (0..=u16::MAX).collect();
        let out = stored(SampleSlice::U16(&all), true, ByteOrder::Big);
        for (v, bytes) in all.iter().zip(out.as_chunks::<2>().0) {
            let stored = i16::from_be_bytes(*bytes);
            assert_eq!(i32::from(stored) + 32768, i32::from(*v), "{v}");
        }
    }

    #[test]
    fn the_flip_at_32_and_64_bits_and_the_byte_orders() {
        let out = stored(SampleSlice::U32(&[0, u32::MAX]), true, ByteOrder::Big);
        assert_eq!(out, [0x80, 0, 0, 0, 0x7f, 0xff, 0xff, 0xff]);
        let out = stored(SampleSlice::U64(&[1 << 63]), true, ByteOrder::Big);
        assert_eq!(out, [0; 8]);
        let out = stored(SampleSlice::U16(&[0x1234]), false, ByteOrder::Little);
        assert_eq!(out, [0x34, 0x12]);
        let out = stored(SampleSlice::I16(&[-1, 0x0102]), false, ByteOrder::Big);
        assert_eq!(out, [0xff, 0xff, 0x01, 0x02]);
    }

    /// Floats keep every bit: a NaN payload, a signalling NaN and `-0.0`.
    #[test]
    fn floats_keep_every_bit() {
        let v = [f32::from_bits(0x7fa0_0001), -0.0, f32::INFINITY];
        let out = stored(SampleSlice::F32(&v), true, ByteOrder::Big);
        let back: Vec<u32> = out
            .as_chunks::<4>()
            .0
            .iter()
            .map(|b| u32::from_be_bytes(*b))
            .collect();
        assert_eq!(back, v.map(f32::to_bits));
        let v = [f64::from_bits(0x7ff0_0000_0000_0001), -0.0];
        let out = stored(SampleSlice::F64(&v), false, ByteOrder::Big);
        assert_eq!(&out[..8], &0x7ff0_0000_0000_0001u64.to_be_bytes());
        assert_eq!(&out[8..], &(-0.0f64).to_bits().to_be_bytes());
    }
}
