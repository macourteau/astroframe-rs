//! Stored-order bytes: a run of native samples as the target stores them, and the XISF byte
//! shuffle over them.
//!
//! The byte order and the sign-bit flip are one pass over the samples (§ Streaming and memory).
//! The flip is the one of FITS 4.0 §4.4.2.5, footnote 9: the most significant bit of each
//! sample is inverted, with no add or subtract, so it is exact for every value of every width.
//! The shuffle is written from the prose of XISF §10.6.3, and is the one shuffle path: a block
//! supplied whole is scattered piece by piece from the run buffer, and an accumulated one in a
//! single call.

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

/// Scatters `stored`, the stored bytes of whole items of `width` bytes that begin at item
/// `first` of a block, into `out`, the block's shuffled form, whose length is the block's.
///
/// §10.6.3 stores the `width` subsets of equally significant bytes as compact subsequences in
/// ascending order: byte `k` of item `i` goes to `k · N + i`, `N` the items of the block. A
/// block is whole samples, so it has no trailing partial item to copy through. The item size is
/// the sample's width, the only one the writer offers.
///
/// `None`, with nothing written, when the items do not lie inside the block: a defect of the
/// caller, which reports it as the internal check it is.
pub(super) fn shuffle(stored: &[u8], first: usize, width: usize, out: &mut [u8]) -> Option<()> {
    if width == 0 || !stored.len().is_multiple_of(width) || !out.len().is_multiple_of(width) {
        return None;
    }
    let items = out.len() / width;
    let count = stored.len() / width;
    if first.checked_add(count).is_none_or(|end| end > items) {
        return None;
    }
    for (i, item) in stored.chunks_exact(width).enumerate() {
        for (k, &byte) in item.iter().enumerate() {
            out[k * items + first + i] = byte;
        }
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A test's own reading of §10.6.3: subset `k` of the equally significant bytes, items in
    /// ascending order.
    fn subsets(input: &[u8], width: usize) -> Vec<u8> {
        let items = input.len() / width;
        (0..width)
            .flat_map(|k| (0..items).map(move |i| input[i * width + k]))
            .collect()
    }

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

    #[test]
    fn the_shuffle_groups_equally_significant_bytes() {
        let input: Vec<u8> = (0..24).collect();
        for width in [2, 4, 8] {
            let mut out = vec![0; input.len()];
            shuffle(&input, 0, width, &mut out).expect("fits");
            assert_eq!(out, subsets(&input, width), "width {width}");
        }
        assert_eq!(
            subsets(&[1, 2, 3, 4, 5, 6], 2),
            [1, 3, 5, 2, 4, 6],
            "the test's own reading"
        );
    }

    /// Pieces scattered at their item offsets make the block a whole scatter makes.
    #[test]
    fn the_shuffle_of_pieces_is_the_shuffle_of_the_block() {
        let input: Vec<u8> = (0..4 * 37).map(|i: u32| (i * 89 % 251) as u8).collect();
        let mut whole = vec![0; input.len()];
        shuffle(&input, 0, 4, &mut whole).expect("fits");
        let mut pieces = vec![0; input.len()];
        for (j, piece) in input.chunks(4 * 5).enumerate() {
            shuffle(piece, j * 5, 4, &mut pieces).expect("fits");
        }
        assert_eq!(pieces, whole);
    }

    #[test]
    fn items_outside_the_block_are_refused_untouched() {
        let mut out = vec![7; 8];
        assert_eq!(shuffle(&[1; 4], 3, 2, &mut out), None);
        assert_eq!(shuffle(&[1; 3], 0, 2, &mut out), None);
        assert_eq!(shuffle(&[1; 2], 0, 0, &mut out), None);
        assert_eq!(shuffle(&[1; 2], usize::MAX, 2, &mut out), None);
        assert_eq!(out, [7; 8]);
    }
}
