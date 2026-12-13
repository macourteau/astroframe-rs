//! The fetch of a block-valued property's bytes.
//!
//! One pipeline for every location form, in the order the pixel path fixes for blocks: obtain
//! the stored bytes, verify the checksum over them (§10.5, §10.6.2), decompress (§10.6),
//! unshuffle (§10.6.3). What comes out is the uncompressed block of §10.4, byte for byte. No
//! byte is swapped, no number is decoded and a `String` block is not validated as UTF-8: the
//! one thing the fetch checks about the bytes is that the block is as long as its dimensions
//! say.
//!
//! The block parsers, `verify` and `decompress` are the pixel path's, called unchanged. The one
//! piece of codec code here is the inverse shuffle as a pass over a buffer, built on the pixel
//! path's own per-byte arithmetic; the pixel path keeps its fused form.
//!
//! **The validation order decides the error class,** so it is fixed, and no block buffer is
//! allocated before step 7:
//!
//! 1. The request: the description belongs to this reader.
//! 2. The stored form: `compression`, then `subblocks`, then `checksum`. A checksum this build
//!    cannot verify is refused here, on the parsed attribute, so an over-cap block that
//!    declares one is `Unsupported` and a refused block is never charged.
//! 3. The sizes: an attachment's placement, after the header region and inside a source of known
//!    length, or the length the text of a block held in the header decodes to, counted without
//!    decoding; the subblock sums; then the decoded size against dimensions × item size. Text
//!    with no whole number of bytes is `Malformed` here, ahead of the caps, because it has no
//!    size for a cap to judge.
//! 4. The per-block cap, on the stored size and the decoded size.
//! 5. The source: an attachment behind a sequential cursor, or further ahead of it than the
//!    skipped-block cap lets it discard.
//! 6. The total, charged here, whether or not the fetch then succeeds.
//! 7. The read or the text decode, the checksum, the decompression, the unshuffle. A character
//!    outside the alphabet, or padding out of place, is `Malformed` here.

use std::sync::Arc;

use crate::error::{Error, Result};
use crate::limits::{Limits, narrow};
use crate::metadata::{
    BlockBytes, BlockDescription, BlockDimensions, BlockStore, PropertyBlock, ReaderId,
    TextEncoding,
};
use crate::options::EqualLengthSubblocks;
use crate::source::Source;
use crate::xisf::block::{
    Encoding, check_subblock_sums, parse_checksum, parse_compression, parse_subblocks,
    unshuffled_byte,
};
use crate::xisf::codec::{self, Codecs};

/// What one reader keeps for its fetches: who it is, what it has admitted, and its codec states.
///
/// No fetched byte is kept. Each fetch reads its block again, so a long-lived reader's size is
/// never a function of what was asked of it, and the caller already holds the result.
///
/// **The codec state is kept, because a fetch is an occurrence.** A block reached through
/// `<Reference>` elements is fetched once per occurrence, twenty bytes of input apiece, and the
/// total cap charges a one-byte block one byte, so it admits every one of them. A state built
/// per fetch, 43 KB for zlib and about 10 KB for zstd, is then a per-occurrence allocation
/// sized by a cap (`docs/intentional-patterns.md`). It is state, not fetched bytes: both codecs
/// reset it at the start of every pair, so what a fetch returns does not depend on the fetch
/// before it.
///
/// **Both codecs' states are kept, unlike the pixel path's [`Codecs::keep_only`].** References
/// alternating between a zlib and a zstd block would otherwise release one state and build the
/// other at every step, the same per-occurrence cost by another door. What a reader holds
/// after its fetches is therefore at most one zlib state (43 KB) and one zstd state: the window
/// the frame declares, which `zstd_window_bytes` caps, and beside it one zstd block of at most
/// 128 KiB. The zstd state is [`Codecs::pieced`] for that reason: decoded in one pull, a block
/// would leave the decoder a buffer its own size for the reader's lifetime.
///
/// **It is not the pixel path's state.** That one lives in the decoder's working set, and a
/// streaming pixel read holds it mid-stream between chunks; a fetch made between two chunks
/// would reset the decompressor under the read. Keeping the two apart leaves every function
/// the pixel path calls as it was.
pub(crate) struct Fetches {
    /// The identity every description this reader reports carries.
    pub(crate) reader: ReaderId,
    /// Where the header region ends: the preamble and the declared XML header. No attachment
    /// starts before it.
    header_end: u64,
    /// The sum of the charges of every fetch admitted so far, against
    /// [`Limits::property_blocks_total_bytes`].
    charged: u64,
    /// The codec states every compressed fetch decodes with, each built on first use.
    codecs: Codecs,
}

impl std::fmt::Debug for Fetches {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Fetches")
            .field("reader", &self.reader)
            .field("header_end", &self.header_end)
            .field("charged", &self.charged)
            .finish_non_exhaustive()
    }
}

impl Fetches {
    pub(crate) fn new(reader: ReaderId, header_end: u64) -> Fetches {
        Fetches {
            reader,
            header_end,
            charged: 0,
            codecs: Codecs::pieced(),
        }
    }

    /// The bytes of the block `block` describes.
    pub(crate) fn fetch<S: Source>(
        &mut self,
        block: &PropertyBlock,
        src: &mut S,
        limits: &Limits,
        reading: EqualLengthSubblocks,
    ) -> Result<BlockBytes> {
        let d: &BlockDescription = &block.description;

        // 1. The request. An attachment offset from one file, applied to another source, would
        //    return unrelated bytes under this property's name; a held block is refused alike,
        //    so the rule does not depend on the location form.
        if d.reader != self.reader {
            return Err(Error::invalid_request(
                "read_property_block: this description was reported by another reader, and only \
                 the reader that reported a block fetches it",
            ));
        }

        // 2. The stored form, in the order `compression`, `subblocks`, `checksum`. Parsed here and
        //    not by the header phase, so a fault in one is this fetch's error and never a
        //    declined image.
        let compression = d
            .compression
            .as_deref()
            .map(parse_compression)
            .transpose()?;
        let subblocks = match d.subblocks.as_deref() {
            None => None,
            // The pixel path's rule: the list describes how compressed data was split, and on
            // an uncompressed block it describes nothing.
            Some(text) if compression.is_none() => {
                return Err(Error::malformed(format!(
                    "subblocks {text:?} appears with no compression attribute, so it describes \
                     nothing"
                )));
            }
            Some(text) => Some(parse_subblocks(text, limits)?),
        };
        let checksum = d.checksum.as_deref().map(parse_checksum).transpose()?;
        if checksum.is_some() && !cfg!(feature = "checksum") {
            // Made here rather than left to `verify`, which would make it at step 7, after the
            // caps are judged and the total is charged. No unverified byte is handed out
            // (§10.5), and the rest of the unit stays readable (§7).
            return Err(Error::unsupported(
                "this property block declares a checksum and this build has the `checksum` \
                 feature disabled; §10.5 makes verification mandatory when the attribute is \
                 present",
            ));
        }

        // 3. The sizes: where the stored bytes are and how many there are, judged on what the
        //    file declares and the source's length where it has one, with nothing read.
        let stored = match &d.stored {
            &BlockStore::Attachment { position, size } => {
                // The pixel path's rule: a block inside the header region would hand back the
                // XML header's own bytes under this property's name.
                if position < self.header_end {
                    return Err(Error::malformed(format!(
                        "the property block attached at offset {position} starts inside the \
                         header region, which ends at {}",
                        self.header_end
                    )));
                }
                let end = position.checked_add(size).ok_or_else(|| {
                    Error::malformed(format!(
                        "the property block attached at offset {position} for {size} bytes \
                         ends past the 64-bit address space"
                    ))
                })?;
                if let Some(len) = src.length()
                    && end > len
                {
                    return Err(Error::malformed(format!(
                        "the property block attached at offset {position} for {size} bytes \
                         runs past the {len}-byte source"
                    )));
                }
                size
            }
            BlockStore::Held {
                form,
                encoding,
                text,
            } => {
                let encoding = held_encoding(*encoding);
                codec::text_len(text, encoding).ok_or_else(|| {
                    Error::malformed(format!(
                        "{} property block: its text is not {}, its count of characters that \
                         are not white space spelling no whole number of bytes",
                        codec::form_name(*form),
                        match encoding {
                            Encoding::Base64 => "Base64",
                            Encoding::Hex => "Base16",
                        }
                    ))
                })? as u64
            }
        };
        let decoded = compression.map_or(stored, |c| c.uncompressed_size);
        if let Some(list) = &subblocks {
            check_subblock_sums(list, stored, decoded)?;
        }
        // Before the caps: a block that contradicts its own dimensions is malformed at any size,
        // and reporting a cap would send the caller to raise a limit that cannot help.
        let declared = match (d.item_size, d.dimensions) {
            (Some(item), BlockDimensions::Vector { length }) => {
                Some(length.checked_mul(u64::from(item)))
            }
            (Some(item), BlockDimensions::Matrix { rows, columns }) => Some(
                rows.checked_mul(columns)
                    .and_then(|n| n.checked_mul(u64::from(item))),
            ),
            // A `String`, a scalar or a type this crate does not define: no length is implied,
            // and the per-block cap is the whole bound.
            _ => None,
        };
        // Checked rather than saturating, so dimensions whose product overflows can match no
        // declared size, `u64::MAX` included.
        if let Some(expected) = declared
            && expected != Some(decoded)
        {
            return Err(Error::malformed(format!(
                "property block: it decodes to {decoded} bytes where {:?} of {}-byte items {}",
                d.dimensions,
                d.item_size.unwrap_or(0),
                match expected {
                    Some(n) => format!("take {n}"),
                    None => "take more than 64-bit arithmetic holds".to_owned(),
                }
            )));
        }

        // 4. The per-block cap, on both sizes, each also narrowed here so that nothing past
        //    admission can fail for a size.
        let cap = limits.property_block_bytes;
        for (what, size) in [("stores", stored), ("decodes to", decoded)] {
            if size > cap {
                return Err(Error::limit(format!(
                    "property block bytes: the block {what} {size} bytes, above the {cap} byte cap"
                )));
            }
        }
        let stored_len = narrow(stored, "property block")?;
        let decoded_len = narrow(decoded, "property block")?;

        // 5. The source, judged after everything the file alone decides, so one file fails the
        //    same way through either source until this step. A sequential source refuses an
        //    attachment behind its cursor, and one further ahead than it may discard; neither
        //    refusal moves the cursor. A block held in the header is available from any source
        //    at any time.
        if let BlockStore::Attachment { position, .. } = d.stored {
            src.reach(position, limits)?;
        }

        // 6. The total, charged on admission and never refunded. Charging on success would
        //    leave a loop of failing fetches free to allocate forever.
        let charge = stored.max(decoded);
        let total = limits.property_blocks_total_bytes;
        let after = self.charged.saturating_add(charge);
        if after > total {
            return Err(Error::limit(format!(
                "property block bytes, total: this reader has admitted {} bytes of property \
                 blocks, and {charge} more would pass the {total} byte cap",
                self.charged
            )));
        }
        self.charged = after;

        // 7. The bytes. At most three buffers, stored, decompressed and unshuffled, each no
        //    larger than the charge.
        let bytes = match &d.stored {
            &BlockStore::Attachment { position, .. } => {
                src.seek_to(position, limits)?;
                let mut bytes = vec![0u8; stored_len];
                src.read_exact(&mut bytes)?;
                bytes
            }
            BlockStore::Held {
                form,
                encoding,
                text,
            } => codec::decode_text(text, held_encoding(*encoding), *form)?,
        };
        if let Some(checksum) = &checksum {
            codec::verify(checksum, &bytes)?;
        }
        let bytes = match compression {
            None => bytes,
            Some(compression) => {
                let mut out = vec![0u8; decoded_len];
                codec::decompress(
                    &mut self.codecs,
                    &bytes,
                    &compression,
                    subblocks.as_deref(),
                    reading,
                    &mut out,
                    limits,
                )?;
                drop(bytes);
                match compression.item_size.filter(|_| compression.shuffled) {
                    None => out,
                    Some(item) => unshuffle(&out, narrow(item, "shuffle item size")?),
                }
            }
        };
        // Wrapped, not copied: a copy would be a fourth buffer the allocation bound does not
        // allow for.
        Ok(BlockBytes {
            shared: Arc::new((d.dimensions, d.byte_order, bytes)),
        })
    }
}

fn held_encoding(encoding: TextEncoding) -> Encoding {
    match encoding {
        TextEncoding::Base64 => Encoding::Base64,
        TextEncoding::Hex => Encoding::Hex,
    }
}

/// Undo §10.6.3's byte shuffle into a buffer of its own: byte for byte the block
/// [`unshuffled_byte`] reads in place on the pixel path, a trailing partial item included.
fn unshuffle(shuffled: &[u8], item_size: usize) -> Vec<u8> {
    (0..shuffled.len())
        .map(|offset| unshuffled_byte(shuffled, item_size, offset))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The standalone pass is the in-place read, byte for byte, for every item size from the
    /// identity through one larger than the block.
    #[test]
    fn the_unshuffle_pass_is_the_pixel_paths_arithmetic() {
        let shuffled: Vec<u8> = (0u8..23).collect();
        for item in 1..=24 {
            let want: Vec<u8> = (0..shuffled.len())
                .map(|k| unshuffled_byte(&shuffled, item, k))
                .collect();
            assert_eq!(unshuffle(&shuffled, item), want, "item size {item}");
        }
        assert_eq!(unshuffle(&[1, 3, 5, 2, 4, 6], 2), [1, 2, 3, 4, 5, 6]);
        assert!(unshuffle(&[], 4).is_empty());
    }
}
