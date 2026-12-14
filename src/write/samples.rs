//! Stored-order bytes: a run of native samples as the target stores them, and the XISF byte
//! shuffle over them.
//!
//! The byte order and the sign-bit flip are one pass over the samples (§ Streaming and memory).
//! The flip is the one of FITS 4.0 §4.4.2.5, footnote 9: the most significant bit of each
//! sample is inverted, with no add or subtract, so it is exact for every value of every width.
//! The shuffle is written from the prose of XISF §10.6.3, and is the one shuffle path: each
//! subblock of the shuffled block is gathered on its own, from the caller's samples when the
//! image is supplied whole and from the accumulated block otherwise.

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

/// Bytes `from` to `from + out.len()` of the shuffled form of `stored`, a block of whole items
/// of `width` bytes, into `out`: one subblock of the shuffled block, gathered from the block in
/// stored order.
///
/// §10.6.3 stores the `width` subsets of equally significant bytes as compact subsequences in
/// ascending order: byte `k` of item `i` goes to `k · N + i`, `N` the items of the block, so
/// shuffled byte `p` is byte `p / N` of item `p % N`. A block is whole samples, so it has no
/// trailing partial item to copy through. The item size is the sample's width, the only one
/// the writer offers.
///
/// `None`, with nothing written, when the bytes asked for do not lie inside the block: a
/// defect of the caller, which reports it as the internal check it is.
pub(super) fn shuffled(stored: &[u8], width: usize, from: usize, out: &mut [u8]) -> Option<()> {
    let items = planes(stored.len(), width, from, out.len())?;
    let mut done = 0;
    while done < out.len() {
        let (k, i) = ((from + done) / items, (from + done) % items);
        let run = (items - i).min(out.len() - done);
        let item = stored.get(i * width..(i + run) * width)?;
        pick(item, width, k, &mut out[done..done + run]);
        done += run;
    }
    Some(())
}

/// [`shuffled`] for a block whose stored bytes are those [`store`] makes of `run`, the whole
/// image's samples: the caller's buffer is strided, a few thousand samples at a time through a
/// buffer on the stack, and no stored-order copy of the block is made.
pub(super) fn shuffled_samples(
    run: SampleSlice<'_>,
    flip: bool,
    order: ByteOrder,
    from: usize,
    out: &mut [u8],
) -> Option<()> {
    let width = run.format().bytes() as usize;
    let items = planes(run.len().checked_mul(width)?, width, from, out.len())?;
    let mut stage = [0u8; STAGE];
    let per_stage = STAGE / width;
    let mut done = 0;
    while done < out.len() {
        let (k, i) = ((from + done) / items, (from + done) % items);
        let run_length = (items - i).min(out.len() - done).min(per_stage);
        let stage = &mut stage[..run_length * width];
        store(part(run, i, i + run_length), flip, order, stage);
        pick(stage, width, k, &mut out[done..done + run_length]);
        done += run_length;
    }
    Some(())
}

/// The bytes of the stack buffer [`shuffled_samples`] stores samples through: a multiple of
/// every sample width.
const STAGE: usize = 4096;

/// The item count `N` of a block of `bytes` bytes of `width`-byte items, when bytes `from` to
/// `from + length` of it exist.
fn planes(bytes: usize, width: usize, from: usize, length: usize) -> Option<usize> {
    if width == 0 || !bytes.is_multiple_of(width) || from.checked_add(length)? > bytes {
        return None;
    }
    Some(bytes / width)
}

/// Byte `k` of each `width`-byte item of `items`, in order, into `out`.
fn pick(items: &[u8], width: usize, k: usize, out: &mut [u8]) {
    for (byte, item) in out.iter_mut().zip(items.chunks_exact(width)) {
        *byte = item[k];
    }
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
            shuffled(&input, width, 0, &mut out).expect("fits");
            assert_eq!(out, subsets(&input, width), "width {width}");
        }
        assert_eq!(
            subsets(&[1, 2, 3, 4, 5, 6], 2),
            [1, 3, 5, 2, 4, 6],
            "the test's own reading"
        );
    }

    /// Subblocks gathered at any cut, a cut inside a plane and one inside an item among them,
    /// make the block a whole gather makes, from the stored bytes and from the samples alike;
    /// the samples are more than the stack buffer holds, so it is refilled.
    #[test]
    fn the_shuffle_of_subblocks_is_the_shuffle_of_the_block() {
        let samples: Vec<u32> = (0..3001u32)
            .map(|i| i.wrapping_mul(2_654_435_761))
            .collect();
        let run = SampleSlice::U32(&samples);
        for (flip, order) in [(false, ByteOrder::Little), (true, ByteOrder::Big)] {
            let input = stored(run, flip, order);
            let whole = subsets(&input, 4);
            for size in [1, 7, 256, 3001, 4096, input.len() - 1, input.len()] {
                let mut pieces = vec![0; input.len()];
                let mut gathered = vec![0; input.len()];
                for (j, (piece, from_samples)) in pieces
                    .chunks_mut(size)
                    .zip(gathered.chunks_mut(size))
                    .enumerate()
                {
                    shuffled(&input, 4, j * size, piece).expect("fits");
                    shuffled_samples(run, flip, order, j * size, from_samples).expect("fits");
                }
                assert_eq!(pieces, whole, "size {size}");
                assert_eq!(gathered, whole, "size {size}, from the samples");
            }
        }
    }

    #[test]
    fn bytes_outside_the_block_are_refused_untouched() {
        let mut out = vec![7; 8];
        assert_eq!(shuffled(&[1; 4], 2, 1, &mut out), None);
        assert_eq!(shuffled(&[1; 9], 2, 0, &mut out[..1]), None);
        assert_eq!(shuffled(&[1; 2], 0, 0, &mut out[..1]), None);
        assert_eq!(shuffled(&[1; 2], 2, usize::MAX, &mut out[..1]), None);
        let run = SampleSlice::U16(&[1, 2]);
        assert_eq!(
            shuffled_samples(run, false, ByteOrder::Little, 1, &mut out[..4]),
            None
        );
        assert_eq!(out, [7; 8]);
    }
}
