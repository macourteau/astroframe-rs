//! The encoders of the XISF write direction: zlib (§10.6.4), LZ4 (§10.6.6) and, under the
//! `libzstd` feature, zstd (§10.6.10), each called slice to slice on one subblock. The one file
//! that names an encoder, and the one where libzstd appears.
//!
//! Nothing here holds a level or a subblock size: both are the plan's, resolved once per image
//! and passed in, and the split follows the size the plan recorded. Nothing here allocates an
//! output either: every encoder writes into the buffer the writer hands it, sized by the
//! codec's bound. Each call is one subblock and makes one stream or frame, with no parameter
//! beyond the level: no window is set on the zstd encoder, whose window follows the level.

use std::io;

use crate::write::Codec;

/// The length of the subblock that starts `at` bytes into a block of `bytes` bytes, cut every
/// `size` bytes, the size the plan recorded for the block, or whole for `None`: `size`, or
/// what is left of the block for the last subblock, which is shorter; 0 at the block's end.
pub(crate) fn subblock(bytes: u64, size: Option<u64>, at: u64) -> u64 {
    let left = bytes.saturating_sub(at);
    size.map_or(left, |size| size.min(left))
}

/// The encoders of one unit, with the state that outlives a subblock: libzstd's compression
/// context, which the opener creates before it writes a byte and every zstd subblock of the
/// unit reuses; the zlib compressor, created at the first zlib subblock and reset for each
/// later one at the same level; and LZ4's hash tables, created at the first subblock that uses
/// each and cleared for each later one.
///
/// The zlib compressor's state is a few hundred kilobytes, and an LZ4 table 8 or 16 KiB,
/// whatever the subblock's length, so a fresh one per subblock made a block cut every few bytes
/// allocate that state once per subblock (the `write_xisf_block` fuzz target found both). Held,
/// each is allocated once, and a reset stream or a cleared table compresses as a new one does.
pub(crate) struct Encoder {
    zstd: Option<Zstd>,
    zlib: Option<(u32, flate2::Compress)>,
    lz4: Lz4Tables,
}

/// LZ4's two hash tables, each made when first used: the one of 16-bit entries for a subblock
/// shorter than 65,535 bytes, the one of 32-bit entries for any other, the choice
/// `lz4_flex::block::compress_into` makes on every call, so a held table writes what a fresh
/// one does.
#[derive(Default)]
struct Lz4Tables {
    small: Option<lz4_flex::block::CompressTable>,
    large: Option<lz4_flex::block::CompressTable>,
}

impl Lz4Tables {
    fn compress(&mut self, input: &[u8], out: &mut [u8]) -> Option<usize> {
        use lz4_flex::block::CompressTable;
        let table = if input.len() < usize::from(u16::MAX) {
            self.small.get_or_insert_with(CompressTable::small)
        } else {
            self.large.get_or_insert_with(CompressTable::large)
        };
        lz4_flex::block::compress_into_with_table(input, out, table).ok()
    }
}

impl Encoder {
    /// The encoders of a unit whose blocks are compressed by zstd at `zstd_level`, or by
    /// another codec or none for `None`. Creating libzstd's context allocates the context
    /// alone, through the Rust global allocator; a refusal is [`io::ErrorKind::OutOfMemory`].
    pub(crate) fn new(zstd_level: Option<i32>) -> io::Result<Encoder> {
        let zstd = match zstd_level {
            Some(level) => Zstd::new(level)?,
            None => None,
        };
        Ok(Encoder {
            zstd,
            zlib: None,
            lz4: Lz4Tables::default(),
        })
    }

    /// `input`, one subblock, compressed under `codec` at the resolved `level` into `out`, the
    /// output buffer of the codec's bound: the compressed length, or `None` for the raw
    /// fallback of §10.6.1.
    ///
    /// Empty output, output not shorter than the input, output that does not fit `out`, and an
    /// encoder error all take that one path, so no encoder outcome is an error, and a
    /// compressed subblock is never exactly as long as its input (which a reader takes for raw
    /// bytes). The one error is not an outcome of the data: an allocation libzstd asked for
    /// inside the call and was refused, [`io::ErrorKind::OutOfMemory`], which no subblock
    /// stored raw may hide.
    pub(crate) fn compress(
        &mut self,
        codec: Codec,
        level: Option<i32>,
        input: &[u8],
        out: &mut [u8],
    ) -> io::Result<Option<usize>> {
        let length = match codec {
            Codec::Zlib => level.and_then(|level| zlib(&mut self.zlib, level, input, out)),
            Codec::Lz4 => self.lz4.compress(input, out),
            Codec::Zstd => match (&mut self.zstd, level) {
                (Some(zstd), Some(level)) => zstd.compress(level, input, out)?,
                _ => None,
            },
        };
        Ok(length.filter(|&n| n > 0 && n < input.len() && n <= out.len()))
    }
}

/// The zlib stream of §10.6.4, header and Adler-32 trailer included, from `flate2` on the
/// `miniz_oxide` backend the reader inflates with, through the unit's compressor in `held`. A
/// stream that does not end inside `out` has not shrunk the subblock.
fn zlib(
    held: &mut Option<(u32, flate2::Compress)>,
    level: i32,
    input: &[u8],
    out: &mut [u8],
) -> Option<usize> {
    use flate2::{Compress, Compression, FlushCompress, Status};
    let level = u32::try_from(level).ok()?;
    let encoder = match held {
        Some((at, encoder)) if *at == level => {
            encoder.reset();
            encoder
        }
        _ => {
            &mut held
                .insert((level, Compress::new(Compression::new(level), true)))
                .1
        }
    };
    match encoder.compress(input, out, FlushCompress::Finish) {
        Ok(Status::StreamEnd) => usize::try_from(encoder.total_out()).ok(),
        Ok(Status::Ok | Status::BufError) | Err(_) => None,
    }
}

/// libzstd's compression context, through the `zstd` crate. Its `with-rust-allocator` feature
/// routes the context and the workspace through the Rust global allocator, whose refusal
/// libzstd reports as its `memory_allocation` code and the crate as
/// [`io::ErrorKind::OutOfMemory`].
#[cfg(feature = "libzstd")]
struct Zstd(zstd::bulk::Compressor<'static>);

#[cfg(feature = "libzstd")]
impl Zstd {
    fn new(level: i32) -> io::Result<Option<Zstd>> {
        zstd::bulk::Compressor::new(level).map(|context| Some(Zstd(context)))
    }

    /// One frame (§10.6.10) holding `input`, at `level`. libzstd allocates its workspace inside
    /// the first call, and again when a later subblock needs a larger one: that refusal is the
    /// error, and every other failure, a frame that does not fit `out` among them, is the raw
    /// fallback.
    fn compress(&mut self, level: i32, input: &[u8], out: &mut [u8]) -> io::Result<Option<usize>> {
        use zstd::zstd_safe::CParameter;
        let context = self.0.context_mut();
        if context
            .set_parameter(CParameter::CompressionLevel(level))
            .is_err()
        {
            return Ok(None);
        }
        match self.0.compress_to_buffer(input, out) {
            Ok(length) => Ok(Some(length)),
            Err(error) if error.kind() == io::ErrorKind::OutOfMemory => Err(error),
            Err(_) => Ok(None),
        }
    }
}

/// A build without `libzstd` has no zstd encoder: its plan refuses `Codec::Zstd` at step 2b,
/// so no unit of it reaches here, and were one to, its blocks would take the raw fallback, which
/// a reader decodes.
#[cfg(not(feature = "libzstd"))]
enum Zstd {}

#[cfg(not(feature = "libzstd"))]
impl Zstd {
    fn new(_level: i32) -> io::Result<Option<Zstd>> {
        Ok(None)
    }

    fn compress(
        &mut self,
        _level: i32,
        _input: &[u8],
        _out: &mut [u8],
    ) -> io::Result<Option<usize>> {
        match *self {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One subblock through a unit's encoders, `zstd_level` naming the level of its zstd
    /// context, or none.
    fn compress_at(
        zstd_level: Option<i32>,
        codec: Codec,
        level: Option<i32>,
        input: &[u8],
        out: &mut [u8],
    ) -> Option<usize> {
        let mut encoder = Encoder::new(zstd_level).expect("a context");
        encoder
            .compress(codec, level, input, out)
            .expect("no allocation is refused")
    }

    fn compress(codec: Codec, level: Option<i32>, input: &[u8], out: &mut [u8]) -> Option<usize> {
        compress_at(None, codec, level, input, out)
    }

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

    /// One unit's zlib compressor, reset between subblocks and replaced when the level changes,
    /// writes each subblock as a compressor made for it alone does.
    #[test]
    fn a_reset_zlib_compressor_writes_what_a_new_one_writes() {
        let smooth: Vec<u8> = (0..4096u32).map(|i| (i / 9) as u8).collect();
        let subblocks = [&smooth[..1000], &smooth[1000..1700], &smooth[1700..]];
        let mut encoder = Encoder::new(None).expect("no context");
        for level in [6, 6, 1, 9, 9] {
            for input in subblocks {
                let (mut held, mut fresh) = (vec![0u8; 8192], vec![0u8; 8192]);
                let n = encoder
                    .compress(Codec::Zlib, Some(level), input, &mut held)
                    .expect("no allocation is refused")
                    .expect("smooth bytes shrink");
                let m = compress(Codec::Zlib, Some(level), input, &mut fresh).expect("shrinks");
                assert_eq!(held[..n], fresh[..m], "level {level}");
            }
        }
    }

    /// One unit's LZ4 tables, held across subblocks of both sizes in either order, write each
    /// subblock as `lz4_flex`'s fresh-table entry point does.
    #[test]
    fn a_held_lz4_table_writes_what_a_new_one_writes() {
        let smooth: Vec<u8> = (0..200_000u32).map(|i| (i / 9) as u8).collect();
        let subblocks = [
            &smooth[..1000],
            &smooth[1000..1700],
            &smooth[..70_000],
            &smooth[1700..4096],
            &smooth[..65_535],
            &smooth[..65_534],
        ];
        let mut encoder = Encoder::new(None).expect("no context");
        for input in subblocks {
            let bound = input.len() + input.len().div_ceil(10) + 20;
            let (mut held, mut fresh) = (vec![0u8; bound], vec![0u8; bound]);
            let n = encoder
                .compress(Codec::Lz4, None, input, &mut held)
                .expect("no allocation is refused")
                .expect("smooth bytes shrink");
            let m = lz4_flex::block::compress_into(input, &mut fresh).expect("fits");
            assert_eq!(held[..n], fresh[..m], "{} bytes", input.len());
        }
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
    /// encoder does not take, and the zstd codec of a unit holding no zstd context, as a build
    /// without `libzstd` holds none.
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

    /// zstd at each admitted level is one frame (§10.6.10), its magic number first, which
    /// `ruzstd`, the reader's decoder, reads back to the input; incompressible input and an
    /// output buffer too small for the frame take the raw fallback. One context serves every
    /// level and every subblock.
    #[cfg(feature = "libzstd")]
    #[test]
    fn zstd_writes_one_frame_per_subblock() {
        use std::io::Read;
        let input: Vec<u8> = (0..4096u32).flat_map(|i| (i % 7).to_le_bytes()).collect();
        let mut encoder = Encoder::new(Some(1)).expect("a context");
        let bound = zstd::zstd_safe::compress_bound(input.len());
        for level in 1..=19 {
            let mut out = vec![0; bound];
            let n = encoder
                .compress(Codec::Zstd, Some(level), &input, &mut out)
                .expect("no allocation is refused")
                .expect("shrinks");
            assert_eq!(out[..4], [0x28, 0xB5, 0x2F, 0xFD], "level {level}");
            let mut back = Vec::new();
            ruzstd::decoding::StreamingDecoder::new(&out[..n])
                .expect("a frame")
                .read_to_end(&mut back)
                .expect("decodes");
            assert_eq!(back, input, "level {level}");
        }
        let noise = random(4096, 11);
        let mut out = vec![0; bound];
        let none = encoder.compress(Codec::Zstd, Some(1), &noise, &mut out);
        assert_eq!(none.expect("no allocation is refused"), None);
        let mut short = vec![0; 4];
        let none = encoder.compress(Codec::Zstd, Some(1), &input, &mut short);
        assert_eq!(none.expect("no allocation is refused"), None);
        let after = encoder.compress(Codec::Zstd, Some(1), &input, &mut out);
        assert!(
            after.expect("no allocation is refused").is_some(),
            "the context recovers"
        );
    }
}
