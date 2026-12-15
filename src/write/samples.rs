//! Stored-order bytes: a run of native samples as the target stores them, and the XISF byte
//! shuffle over them.
//!
//! The byte order and the sign-bit flip are one pass over the samples (§ Streaming and memory).
//! The flip is the one of FITS 4.0 §4.4.2.5, footnote 9: the most significant bit of each
//! sample is inverted, with no add or subtract, so it is exact for every value of every width.
//! The shuffle is written from the prose of XISF §10.6.3, and is the one shuffle path: each
//! subblock of the shuffled block is gathered on its own, from the caller's samples when the
//! image is supplied whole and from the accumulated block otherwise.
//!
//! `Normal` pixel storage interleaves the channels: the block is the samples pixel by pixel, a
//! pixel's channels one after another, where the caller's buffer holds each channel whole.
//! [`Interleave`] names that reordering. It moves bytes and changes no sample, so it is applied
//! to the stored bytes of a sample, after [`store`] has made them, and a cut of the block may
//! fall between the channels of one pixel.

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

/// The geometry of an image stored in `Normal` pixel storage: the stored sample `j` is channel
/// `j % channels` of pixel `j / channels`, which the caller's channel-planar buffer holds at
/// `(j % channels) * plane + j / channels`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Interleave {
    pub channels: usize,
    /// The samples of one channel.
    pub plane: usize,
    /// The samples of one row of one channel.
    pub width: usize,
}

/// [`store`] for `run`, whose sample `i` lands at byte `i * stride * width` of `out` rather
/// than at `i * width`: the stored bytes of one channel's samples among the others'. `None`,
/// with the bytes stored so far left in `out`, when a sample would lie past its end.
pub(super) fn store_strided(
    run: SampleSlice<'_>,
    stride: usize,
    flip: bool,
    order: ByteOrder,
    out: &mut [u8],
) -> Option<()> {
    let width = run.format().bytes() as usize;
    let mut stage = [0u8; STAGE];
    let per_stage = STAGE / width;
    let mut at = 0;
    while at < run.len() {
        let to = run.len().min(at + per_stage);
        let stage = &mut stage[..(to - at) * width];
        store(part(run, at, to), flip, order, stage);
        for (k, bytes) in stage.chunks_exact(width).enumerate() {
            let begin = (at + k).checked_mul(stride)?.checked_mul(width)?;
            out.get_mut(begin..begin.checked_add(width)?)?
                .copy_from_slice(bytes);
        }
        at = to;
    }
    Some(())
}

/// Stored samples `first` to `first + out.len() / width` of the interleaved block of `run`,
/// the whole image in channel-planar order: [`store`], in the order `layout` gives, with
/// no stored-order copy of the image. `None`, with `out` partly written, when the samples asked
/// for do not lie inside the block.
pub(super) fn store_items(
    run: SampleSlice<'_>,
    layout: Option<Interleave>,
    flip: bool,
    order: ByteOrder,
    first: usize,
    out: &mut [u8],
) -> Option<()> {
    let width = run.format().bytes() as usize;
    let items = out.len() / width;
    let Some(layout) = layout else {
        let to = first.checked_add(items).filter(|&to| to <= run.len())?;
        store(part(run, first, to), flip, order, out);
        return Some(());
    };
    let Interleave {
        channels, plane, ..
    } = layout;
    let end = first.checked_add(items)?;
    if channels == 0 || end > plane.checked_mul(channels)? || run.len() != plane * channels {
        return None;
    }
    for channel in 0..channels {
        // The first stored sample at or after `first` that is this channel's, and how many of
        // the channel's samples the range holds.
        let begin = first + (channel + channels - first % channels) % channels;
        if begin >= end {
            continue;
        }
        let count = (end - 1 - begin) / channels + 1;
        let from = channel * plane + begin / channels;
        let samples = part(run, from, from + count);
        store_strided(
            samples,
            channels,
            flip,
            order,
            out.get_mut((begin - first) * width..)?,
        )?;
    }
    Some(())
}

/// Stored samples `first` to `first + out.len() / width` of the interleaved form of one row of
/// `channels` channels of `row_width` samples, held one channel after another as `row`, in
/// stored bytes of `width` bytes a sample, into `out`.
pub(super) fn interleave_row(
    row: &[u8],
    channels: usize,
    row_width: usize,
    width: usize,
    first: usize,
    out: &mut [u8],
) -> Option<()> {
    let items = channels.checked_mul(row_width)?;
    if row.len() != items.checked_mul(width)? || first.checked_add(out.len() / width)? > items {
        return None;
    }
    for (k, bytes) in out.chunks_exact_mut(width).enumerate() {
        let j = first.checked_add(k)?;
        let (pixel, channel) = (j / channels, j % channels);
        let at = (channel * row_width + pixel) * width;
        bytes.copy_from_slice(row.get(at..at + width)?);
    }
    Some(())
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

/// [`shuffled`] for a block whose stored bytes are those [`store_items`] makes of `run`, the
/// whole image's samples: the caller's buffer is strided, a few thousand samples at a time
/// through a buffer on the stack, and no stored-order copy of the block is made.
pub(super) fn shuffled_samples(
    run: SampleSlice<'_>,
    layout: Option<Interleave>,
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
        store_items(run, layout, flip, order, i, stage)?;
        pick(stage, width, k, &mut out[done..done + run_length]);
        done += run_length;
    }
    Some(())
}

/// The bytes of the stack buffer [`shuffled_samples`] stores samples through: a multiple of
/// every sample width.
pub(super) const STAGE: usize = 4096;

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
                    shuffled_samples(run, None, flip, order, j * size, from_samples).expect("fits");
                }
                assert_eq!(pieces, whole, "size {size}");
                assert_eq!(gathered, whole, "size {size}, from the samples");
            }
        }
    }

    /// The test's own reading of `Normal` storage: pixel by pixel, each pixel's channels.
    fn weave<T: Copy>(planar: &[T], channels: usize) -> Vec<T> {
        let plane = planar.len() / channels;
        (0..planar.len())
            .map(|j| planar[(j % channels) * plane + j / channels])
            .collect()
    }

    /// Every window of the interleaved block, one that starts or ends between the channels of a
    /// pixel among them, is stored as the same bytes of the block woven by hand, at every
    /// channel count and width, and a window outside the block is refused.
    #[test]
    fn a_window_of_the_interleaved_block_is_the_block_cut_there() {
        for channels in [1usize, 2, 3, 4] {
            let planar: Vec<u32> = (0..channels as u32 * 6)
                .map(|i| i.wrapping_mul(0x0101_0101) ^ 0x8000_0001)
                .collect();
            let layout = Some(Interleave {
                channels,
                plane: 6,
                width: 3,
            });
            for order in [ByteOrder::Little, ByteOrder::Big] {
                let want = stored(SampleSlice::U32(&weave(&planar, channels)), true, order);
                let n = planar.len();
                for first in 0..=n {
                    for to in first..=n {
                        let mut out = vec![0; (to - first) * 4];
                        store_items(
                            SampleSlice::U32(&planar),
                            layout,
                            true,
                            order,
                            first,
                            &mut out,
                        )
                        .expect("inside");
                        assert_eq!(out, want[first * 4..to * 4], "{channels}: {first}..{to}");
                    }
                }
                let mut out = vec![0; 8];
                let past = store_items(
                    SampleSlice::U32(&planar),
                    layout,
                    true,
                    order,
                    n - 1,
                    &mut out,
                );
                assert_eq!(past, None, "{channels}");
            }
        }
    }

    /// A channel's samples stored at a stride leave the bytes between them alone, and one past
    /// the end of the buffer is refused.
    #[test]
    fn a_strided_store_touches_only_its_own_samples() {
        let mut out = [0xaa; 14];
        store_strided(
            SampleSlice::U16(&[0x0102, 0x0304, 0x0506]),
            3,
            false,
            ByteOrder::Big,
            &mut out,
        )
        .expect("fits");
        assert_eq!(
            out,
            [
                1, 2, 0xaa, 0xaa, 0xaa, 0xaa, 3, 4, 0xaa, 0xaa, 0xaa, 0xaa, 5, 6
            ]
        );
        let mut short = [0; 13];
        let run = SampleSlice::U16(&[1, 2, 3]);
        assert_eq!(
            store_strided(run, 3, false, ByteOrder::Big, &mut short),
            None
        );
    }

    /// The shuffle of an interleaved block gathered from the caller's samples is the shuffle of
    /// the block woven by hand, at cuts through a pixel's channels.
    #[test]
    fn the_shuffle_of_an_interleaved_block_is_gathered_from_the_planar_samples() {
        let planar: Vec<u16> = (0..3 * 2500u32).map(|i| (i * 7919) as u16).collect();
        let layout = Some(Interleave {
            channels: 3,
            plane: 2500,
            width: 50,
        });
        for (flip, order) in [(false, ByteOrder::Little), (true, ByteOrder::Big)] {
            let block = stored(SampleSlice::U16(&weave(&planar, 3)), flip, order);
            let whole = subsets(&block, 2);
            for size in [1, 5, 4096, 4097, block.len()] {
                let mut gathered = vec![0; block.len()];
                for (j, piece) in gathered.chunks_mut(size).enumerate() {
                    let run = SampleSlice::U16(&planar);
                    shuffled_samples(run, layout, flip, order, j * size, piece).expect("fits");
                }
                assert_eq!(gathered, whole, "size {size}");
            }
        }
    }

    /// A row held channel by channel is woven pixel by pixel, from any item.
    #[test]
    fn a_held_row_is_woven_pixel_by_pixel() {
        // Two bytes a sample, three channels of four samples: channel 0 is 10.., 1 is 20.., 2 is 30..
        let row: Vec<u8> = (0..3u8)
            .flat_map(|c| (0..4u8).flat_map(move |p| [10 * (c + 1) + p, 0]))
            .collect();
        let mut all = vec![0; 24];
        interleave_row(&row, 3, 4, 2, 0, &mut all).expect("whole");
        let firsts: Vec<u8> = all.chunks(2).map(|b| b[0]).collect();
        assert_eq!(firsts, [10, 20, 30, 11, 21, 31, 12, 22, 32, 13, 23, 33]);
        let mut part = vec![0; 8];
        interleave_row(&row, 3, 4, 2, 5, &mut part).expect("from the middle of a pixel");
        assert_eq!(part, all[10..18]);
        assert_eq!(interleave_row(&row, 3, 4, 2, 10, &mut part), None);
        assert_eq!(interleave_row(&row[2..], 3, 4, 2, 0, &mut part), None);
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
            shuffled_samples(run, None, false, ByteOrder::Little, 1, &mut out[..4]),
            None
        );
        assert_eq!(out, [7; 8]);
    }
}
