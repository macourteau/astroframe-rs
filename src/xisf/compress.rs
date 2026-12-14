//! The encoders of the XISF write direction: zlib (§10.6.4) and LZ4 (§10.6.6), each called
//! slice to slice on one subblock. The one file that names an encoder.
//!
//! Nothing here holds a level or a subblock size: both are the plan's, resolved once per image
//! and passed in, and the split follows the size the plan recorded. Nothing here allocates an
//! output either: every encoder writes into the buffer the writer hands it, sized by the
//! codec's bound. Each call is one subblock and makes one stream, with no parameter beyond the
//! level.

use crate::write::Codec;

/// The length of the subblock that starts `at` bytes into a block of `bytes` bytes, cut every
/// `size` bytes, the size the plan recorded for the block, or whole for `None`: `size`, or
/// what is left of the block for the last subblock, which is shorter; 0 at the block's end.
pub(crate) fn subblock(bytes: u64, size: Option<u64>, at: u64) -> u64 {
    let left = bytes.saturating_sub(at);
    size.map_or(left, |size| size.min(left))
}

/// `input`, one subblock, compressed under `codec` at the resolved `level` into `out`, the
/// output buffer of the codec's bound: the compressed length, or `None` for the raw fallback
/// of §10.6.1.
///
/// Empty output, output not shorter than the input, output that does not fit `out`, and an
/// encoder error all take that one path, so no encoder outcome is an error, and a compressed
/// subblock is never exactly as long as its input (which a reader takes for raw bytes).
pub(crate) fn compress(
    codec: Codec,
    level: Option<i32>,
    input: &[u8],
    out: &mut [u8],
) -> Option<usize> {
    let length = match codec {
        Codec::Zlib => zlib(level?, input, out)?,
        Codec::Lz4 => lz4_flex::block::compress_into(input, out).ok()?,
        // A build without `libzstd` refuses `Codec::Zstd` at step 2b of the plan, so no block
        // arrives here under it; were one to, its raw bytes are a block a reader decodes.
        Codec::Zstd => return None,
    };
    (length > 0 && length < input.len() && length <= out.len()).then_some(length)
}

/// The zlib stream of §10.6.4, header and Adler-32 trailer included, from `flate2` on the
/// `miniz_oxide` backend the reader inflates with. A stream that does not end inside `out` has
/// not shrunk the subblock.
fn zlib(level: i32, input: &[u8], out: &mut [u8]) -> Option<usize> {
    use flate2::{Compress, Compression, FlushCompress, Status};
    let level = u32::try_from(level).ok()?;
    let mut encoder = Compress::new(Compression::new(level), true);
    match encoder.compress(input, out, FlushCompress::Finish) {
        Ok(Status::StreamEnd) => usize::try_from(encoder.total_out()).ok(),
        Ok(Status::Ok | Status::BufError) | Err(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Bytes no encoder shrinks: a xorshift stream.
    fn random(n: usize, mut state: u64) -> Vec<u8> {
        (0..n)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                state as u8
            })
            .collect()
    }

    fn inflate(stored: &[u8]) -> Vec<u8> {
        use std::io::Read;
        let mut out = Vec::new();
        flate2::read::ZlibDecoder::new(stored)
            .read_to_end(&mut out)
            .expect("a zlib stream");
        out
    }

    /// The recorded size cuts every `size` bytes, the last subblock shorter, a boundary inside
    /// a sample included: 528 bytes in sevens are 75 of seven and one of three. A block recorded
    /// whole, or under a size past its length, is one subblock.
    #[test]
    fn the_block_is_cut_every_recorded_size() {
        let lengths = |bytes: u64, size: Option<u64>| {
            let mut at = 0;
            let mut out = Vec::new();
            while at < bytes {
                let n = subblock(bytes, size, at);
                out.push(n);
                at += n;
            }
            assert_eq!(subblock(bytes, size, at), 0, "nothing past the end");
            out
        };
        let sevens = lengths(528, Some(7));
        assert_eq!(sevens.len(), 76);
        assert!(sevens[..75].iter().all(|&n| n == 7));
        assert_eq!(sevens[75], 3);
        assert_eq!(lengths(528, None), [528]);
        assert_eq!(lengths(528, Some(528)), [528]);
        assert_eq!(lengths(528, Some(529)), [528]);
        assert_eq!(lengths(528, Some(527)), [527, 1]);
        let cut = 1u64 << 30;
        assert_eq!(lengths(cut + 2, Some(cut)), [cut, 2]);
    }

    /// zlib at each level is the zlib format, header included, and inflates to its input; LZ4
    /// is the bare block, which `lz4_flex`'s own block decoder reads back at the input's size.
    #[test]
    fn each_codec_writes_its_own_format() {
        let input: Vec<u8> = (0..4096u32).flat_map(|i| (i % 7).to_le_bytes()).collect();
        for level in 1..=9 {
            let mut out = vec![0; input.len()];
            let n = compress(Codec::Zlib, Some(level), &input, &mut out).expect("shrinks");
            // CMF: deflate with a 32 KiB window; the header is a multiple of 31.
            assert_eq!(out[0], 0x78, "level {level}");
            assert_eq!(u16::from_be_bytes([out[0], out[1]]) % 31, 0);
            assert_eq!(inflate(&out[..n]), input, "level {level}");
        }
        let mut out = vec![0; input.len() + input.len().div_ceil(10) + 20];
        let n = compress(Codec::Lz4, None, &input, &mut out).expect("shrinks");
        let back = lz4_flex::block::decompress(&out[..n], input.len()).expect("a bare block");
        assert_eq!(back, input);
    }

    /// The raw fallback: incompressible input, a buffer too small for the stream, a level the
    /// encoder does not take, and the zstd codec of a build without `libzstd`.
    #[test]
    fn every_failure_to_shrink_is_the_raw_fallback() {
        let input = random(4096, 11);
        let mut zlib_out = vec![0; input.len()];
        assert_eq!(compress(Codec::Zlib, Some(9), &input, &mut zlib_out), None);
        let mut lz4_out = vec![0; input.len() + input.len().div_ceil(10) + 20];
        assert_eq!(compress(Codec::Lz4, None, &input, &mut lz4_out), None);
        let compressible = vec![0u8; 4096];
        let mut short = vec![0; 4];
        assert_eq!(
            compress(Codec::Zlib, Some(1), &compressible, &mut short),
            None
        );
        assert_eq!(compress(Codec::Lz4, None, &compressible, &mut short), None);
        assert_eq!(
            compress(Codec::Zlib, Some(-1), &compressible, &mut zlib_out),
            None
        );
        assert_eq!(
            compress(Codec::Zlib, None, &compressible, &mut zlib_out),
            None
        );
        assert_eq!(
            compress(Codec::Zstd, Some(3), &compressible, &mut zlib_out),
            None
        );
        assert_eq!(compress(Codec::Lz4, None, &[], &mut lz4_out), None);
    }

    /// An output exactly as long as the input is not shorter, so it is never returned: the
    /// input here is found by search, its zlib stream from `flate2` called directly being
    /// exactly its length.
    #[test]
    fn an_output_of_the_inputs_length_is_raw() {
        use std::io::Write;
        let head = random(200, 5);
        let equal = (0..400)
            .map(|zeros| {
                let mut input = head.clone();
                input.resize(head.len() + zeros, 0);
                input
            })
            .find(|input| {
                let mut e =
                    flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::new(1));
                e.write_all(input).expect("encodes");
                e.finish().expect("finishes").len() == input.len()
            })
            .expect("an input whose stream is exactly its length");
        let mut out = vec![0; equal.len() + 64];
        assert_eq!(compress(Codec::Zlib, Some(1), &equal, &mut out), None);
    }
}
