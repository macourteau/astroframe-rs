//! The FITS decoder: the HDU walk and big-endian sample decode.
//!
//! Structure, card layout, the data-unit size formula and the value grammar are in FITS
//! Standard 4.0 and are not restated here. What is here is what the standard leaves open,
//! plus the hazards whose cost of getting wrong is silent.
//!
//! What one HDU's cards *mean* — the decline table, the size formula, the `Header` they
//! assemble into — is [`crate::fits::hdu`]. This module supplies the lists and holds the
//! position.

use std::sync::Arc;

use crate::error::{Error, Result};
use crate::fits::cards::{BLOCK, block_has_end, fold_cards};
use crate::fits::hdu::{
    Sizing, UnitSize, build_header, data_unit_size, is_image_position, keyword_value,
    structural_value,
};
use crate::header::{Header, RowOrder};
use crate::keyword_text::lex_logical;
use crate::limits::{Limits, narrow};
use crate::metadata::{BlockBytes, Keyword, KeywordOrigin, PropertyBlock};
use crate::options::DecodeOptions;
use crate::reader::{ChunkMeta, PixelPlan};
use crate::samples::{SampleSlice, Samples, slice_samples};
use crate::source::Source;

/// One HDU's parsed header, before any decision about whether to sit on it.
#[derive(Debug)]
struct Hdu {
    /// Shared rather than owned, so that handing this HDU's cards to the `Header` it builds
    /// costs a refcount. See `KeywordSet` for what the copy cost when it was one.
    keywords: Arc<[Keyword]>,
    /// The five sizing keywords, lexed once for this HDU rather than once per consumer.
    sizing: Sizing,
    /// Where this HDU's data unit starts.
    data_start: u64,
    /// `XTENSION`'s value, trimmed; `None` for the primary HDU.
    xtension: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Position {
    /// Nothing selected yet.
    Start,
    /// Sitting on an image position, decodable or declined.
    OnImage,
    /// The walk ended, normally or otherwise.
    Done,
}

/// What the reader needs to deliver pixels from the position it sits on.
#[derive(Debug)]
struct PixelState {
    data_start: u64,
    width: u32,
    height: u32,
    selected: Option<u32>,
    /// The next file row to deliver, counted over `height * channels` rows.
    next_file_row: u64,
    /// How many rows this decode delivers in total.
    rows_to_deliver: u64,
    raw: Vec<u8>,
    scratch: Samples,
}

/// A FITS source, walked forward one image at a time.
#[derive(Debug)]
pub(crate) struct Decoder {
    /// The primary header's cards, re-tagged `PrimaryHeader` — the list every image
    /// extension's report ends with, held once for the whole source.
    ///
    /// It is also what `INHERIT` reads the primary's `BSCALE` and `BZERO` from: `reorigin`
    /// rewrites the origin and nothing else, and the lookup reads a card's name, its value and
    /// its value kind. A second, un-re-origined copy of the same list is therefore one whole
    /// `Vec<Keyword>` retained per source for a difference none of its readers can see.
    primary_keywords: Arc<[Keyword]>,
    /// The primary's `ROWORDER`, classified **once for the source**.
    ///
    /// `INHERIT = T` applies it to every extension, and a `ROWORDER` value is a keyword value
    /// — bounded by `Assembled keyword value`, not by one card's eighty bytes, a `CONTINUE`
    /// chain assembling it. Classifying it per image position built one copy per extension:
    /// 189 MB allocated and 64 MB held live from a 1.06 MB input. Held classified rather than
    /// as text, so the applied value is a clone of an `Arc` at each position.
    primary_row_order: RowOrder,
    position: Position,
    /// The HDU whose header is parsed and whose data unit has not been consumed.
    pending: Option<Hdu>,
    /// The HDU the reader is sitting on.
    current: Option<Hdu>,
    header: Option<Header>,
    pixels: Option<PixelState>,
    /// Set once the current image's samples have been read, which is what makes a
    /// re-read need a seek. Distinct from the cursor having reached the *padded* end of the
    /// data unit, which is what the walk needs and which FITS rounds up to 2880 bytes.
    pixels_read: bool,
}

impl Decoder {
    /// Parse the primary header and stop. No image is selected: construction reads only
    /// enough to identify the format and parse the first header unit.
    pub(crate) fn new<S: Source>(
        signature: &[u8; 8],
        src: &mut S,
        limits: &Limits,
    ) -> Result<Decoder> {
        let region = read_header_region(signature, src, limits)?;
        let keywords = fold_cards(
            &region,
            KeywordOrigin::Image,
            limits.fits_header_cards,
            limits.keyword_value_bytes,
        )?;

        // Validation order, step 2: `SIMPLE` before anything structural.
        match structural_value(&keywords, "SIMPLE").and_then(lex_logical) {
            Some(true) => {}
            Some(false) => {
                return Err(Error::unsupported(
                    "SIMPLE = F: this file does not conform to the FITS standard, and this \
                     version reads only conforming files",
                ));
            }
            None => {
                return Err(Error::malformed(
                    "the primary header's SIMPLE card is missing or is not a logical value",
                ));
            }
        }

        let data_start = src.position();
        Ok(Decoder {
            primary_keywords: reorigin(&keywords, KeywordOrigin::PrimaryHeader).into(),
            primary_row_order: keyword_value(&keywords, "ROWORDER")
                .map(RowOrder::classify)
                .unwrap_or(RowOrder::Unspecified),
            position: Position::Start,
            pending: Some(Hdu {
                sizing: Sizing::read(&keywords),
                keywords: keywords.into(),
                data_start,
                xtension: None,
            }),
            current: None,
            header: None,
            pixels: None,
            pixels_read: false,
        })
    }

    pub(crate) fn header(&self) -> Option<&Header> {
        self.header.as_ref()
    }

    /// FITS declares no `bounds`, so there is never any declared text to preserve.
    pub(crate) fn declared_bounds_text(&self) -> Option<String> {
        None
    }

    /// A FITS reader reports no property, so every description handed to it came from another
    /// reader.
    pub(crate) fn read_property_block<S: Source>(
        &mut self,
        _block: &PropertyBlock,
        _src: &mut S,
        _options: &DecodeOptions,
    ) -> Result<BlockBytes> {
        Err(Error::invalid_request(
            "read_property_block: this description was reported by another reader; a FITS \
             reader reports no property block",
        ))
    }

    /// Advance to the next image position.
    ///
    /// Non-image extensions are **skipped**, not errors: a file may legitimately interleave
    /// tables between images, and refusing the source over one would reject ordinary MEF
    /// files. An `IMAGE` extension declaring `NAXIS = 0` is skipped with them, since it holds
    /// no image either — the same header content must not classify differently for sitting in
    /// an extension rather than in the primary.
    pub(crate) fn next_image<S: Source>(&mut self, src: &mut S, limits: &Limits) -> Result<bool> {
        if self.position == Position::Done {
            return Ok(false);
        }

        if self.position == Position::OnImage {
            // Step over the image we were sitting on. An HDU whose data unit cannot be sized
            // has no resumption point — inventing one misparses every HDU after it — so the
            // walk ends here rather than guessing.
            if let Err(e) = self.consume_current(src, limits) {
                self.position = Position::Done;
                return Err(e);
            }
            match read_next_hdu(src, limits) {
                Ok(next) => self.pending = next,
                Err(e) => {
                    self.position = Position::Done;
                    return Err(e);
                }
            }
        }

        let mut traversed: u32 = 0;
        loop {
            let Some(hdu) = self.pending.take() else {
                self.position = Position::Done;
                self.header = None;
                return Ok(false);
            };

            if is_image_position(&hdu.keywords, hdu.xtension.as_deref(), &hdu.sizing) {
                let header = build_header(
                    &hdu.keywords,
                    hdu.xtension.as_deref(),
                    &hdu.sizing,
                    &self.primary_keywords,
                    &self.primary_row_order,
                );
                self.header = Some(header);
                self.current = Some(hdu);
                self.position = Position::OnImage;
                self.pixels = None;
                self.pixels_read = false;
                return Ok(true);
            }

            // A position the walk steps over rather than sits on. Both kinds count against
            // the traversal cap: over a pipe there is no file length to terminate the loop,
            // and a hang is what invariant I5 names alongside panics.
            traversed = traversed.saturating_add(1);
            if traversed > limits.hdus_per_advance {
                self.position = Position::Done;
                return Err(Error::limit(format!(
                    "HDUs traversed per advance: more than {} extensions were stepped over \
                     inside one next_image()",
                    limits.hdus_per_advance
                )));
            }

            let outcome =
                skip_data_unit(&hdu, src, limits).and_then(|()| read_next_hdu(src, limits));
            match outcome {
                Ok(next) => self.pending = next,
                Err(e) => {
                    self.position = Position::Done;
                    return Err(e);
                }
            }
        }
    }

    /// Skip whatever remains of the current image's data.
    pub(crate) fn abandon<S: Source>(&mut self, src: &mut S, limits: &Limits) -> Result<()> {
        self.consume_current(src, limits)
    }

    /// Move the cursor to the **padded** end of the current HDU's data unit.
    ///
    /// Always computed rather than tracked: the pixel phase reads only the sample bytes, and
    /// FITS pads a data unit up to the 2880-byte block boundary. Resuming the walk from the
    /// unpadded end misparses every HDU after it.
    fn consume_current<S: Source>(&mut self, src: &mut S, limits: &Limits) -> Result<()> {
        let Some(hdu) = self.current.as_ref() else {
            return Ok(());
        };
        let end = match data_unit_size(&hdu.keywords, &hdu.sizing, hdu.xtension.is_none()) {
            // `checked_add`, not `+`. `data_unit_size` checks its own arithmetic and can still
            // hand back a legitimate `18446744073709551360` — the largest multiple of 2880
            // below `u64::MAX` — from `NAXIS1 = 9223372036854774368` at `BITPIX = 16`, inside
            // one 2880-byte primary header with no cap raised. Adding the file offset to that
            // overflows, which is a panic under the overflow checks the test and fuzz profiles
            // use and a silent wrap without them. § Errors names this outcome: size arithmetic
            // that overflows the u64 the computation runs in is `Malformed` from the *next*
            // `next_image()`, which is where this sits. `skip_data_unit` never had the defect
            // because it skips the two spans separately rather than summing them.
            UnitSize::Bytes(n) => match hdu.data_start.checked_add(n) {
                Some(end) => end,
                None => {
                    return Err(Error::malformed(format!(
                        "cannot size the data unit at offset {}: its {n}-byte extent ends past u64; \
                         there is no resumption point, so the walk ends here",
                        hdu.data_start
                    )));
                }
            },
            UnitSize::Unsizable(why) => {
                return Err(Error::malformed(format!(
                    "cannot size the data unit at offset {}: {why}; there is no resumption \
                     point, so the walk ends here",
                    hdu.data_start
                )));
            }
        };
        if src.position() < end {
            src.skip(end - src.position(), limits)?;
        }
        self.pixels = None;
        Ok(())
    }

    // ------------------------------------------------------------- pixel phase

    pub(crate) fn begin_pixels<S: Source>(
        &mut self,
        src: &mut S,
        limits: &Limits,
        plan: &PixelPlan,
    ) -> Result<()> {
        let hdu = self
            .current
            .as_ref()
            .ok_or_else(|| Error::invalid_request("no image is selected"))?;
        let header = self
            .header
            .as_ref()
            .ok_or_else(|| Error::invalid_request("no image is selected"))?;

        if self.pixels_read {
            if !src.is_seekable() {
                return Err(Error::unsupported(
                    "re-reading an image's pixels needs a seekable source; this one is \
                     forward-only",
                ));
            }
            self.pixels_read = false;
        }

        let g = header
            .geometry
            .ok_or_else(|| Error::invalid_request("this position reports no geometry"))?;
        let format = header
            .sample_format
            .ok_or_else(|| Error::invalid_request("this position reports no sample format"))?;

        let sample_bytes = u64::from(format.bytes());
        let stored = g
            .total_samples()
            .checked_mul(sample_bytes)
            .ok_or_else(|| Error::malformed("geometry times sample width overflows u64"))?;

        // On a source of known length, geometry gets a second and much tighter bound: an
        // uncompressed image cannot need more stored bytes than the file contains. It runs
        // here rather than during header decode, and that placement is load-bearing — a
        // size-capped *prefix* handed to `Reader::seekable` has exactly this shape, and
        // refusing it would break header-only decode.
        if let Some(len) = src.length() {
            let need = hdu.data_start.saturating_add(stored);
            if need > len {
                return Err(Error::malformed(format!(
                    "geometry {}x{}x{} at {} bytes per sample needs {stored} bytes from offset \
                     {}, but the source is {len} bytes long",
                    g.width, g.height, g.channels, sample_bytes, hdu.data_start
                )));
            }
        }

        // The row-shaped staging buffer is one of the buffers `Materialized bytes` governs,
        // measured at its own size before it is sized. Nothing forbids a huge image being a
        // single row.
        let row_bytes = u64::from(g.width) * sample_bytes;
        if row_bytes > limits.materialized_bytes {
            return Err(Error::limit(format!(
                "materialized bytes: one row of {} samples at {sample_bytes} bytes is \
                 {row_bytes} bytes, above the {} byte cap",
                g.width, limits.materialized_bytes
            )));
        }
        let row_bytes = narrow(row_bytes, "row staging buffer")?;

        src.seek_to(hdu.data_start, limits)?;

        let rows_to_deliver = match plan.selected_channel {
            Some(_) => u64::from(g.height),
            None => u64::from(g.height) * u64::from(g.channels),
        };

        self.pixels = Some(PixelState {
            data_start: hdu.data_start,
            width: g.width,
            height: g.height,
            selected: plan.selected_channel,
            next_file_row: 0,
            rows_to_deliver,
            raw: vec![0u8; row_bytes],
            scratch: Samples::zeroed(format, g.width as usize),
        });
        Ok(())
    }

    pub(crate) fn next_chunk<S: Source>(
        &mut self,
        src: &mut S,
        limits: &Limits,
    ) -> Result<Option<ChunkMeta>> {
        let Some(p) = self.pixels.as_mut() else {
            return Ok(None);
        };
        if p.next_file_row >= p.rows_to_deliver {
            // Stepping over the rest of the data unit is `consume_current`'s job: it knows
            // the *padded* end, which is what the walk resumes from.
            self.pixels_read = true;
            return Ok(None);
        }

        // With `Planar` storage the unwanted channels are contiguous runs, so a narrowed
        // decode skips them outright rather than reading and discarding samples one by one.
        let (file_row, dest_start) = match p.selected {
            Some(k) => {
                let y = p.next_file_row;
                (
                    u64::from(k) * u64::from(p.height) + y,
                    y * u64::from(p.width),
                )
            }
            None => (p.next_file_row, p.next_file_row * u64::from(p.width)),
        };

        // Checked, though the byte-extent gate in `Reader::check_total_samples` already makes
        // this unreachable: `file_row * row_bytes` is strictly less than the frame's byte
        // extent, and a geometry whose extent does not fit `u64` never gets here. Written
        // checked anyway, because that argument lives in another module and a later change to
        // the gate would re-open this silently. The XISF twin of this line was a bare `+` on a
        // *declared* offset and did overflow — see `src/xisf/decoder.rs`.
        let row_offset = (p.raw.len() as u64)
            .checked_mul(file_row)
            .and_then(|at| p.data_start.checked_add(at))
            .ok_or_else(|| {
                Error::limit(format!(
                    "row offset: the data unit at {} plus row {file_row} at {} bytes a row \
                     ends past the 64-bit arithmetic every offset here runs in",
                    p.data_start,
                    p.raw.len()
                ))
            })?;
        if src.position() != row_offset {
            src.seek_to(row_offset, limits)?;
        }
        src.read_exact(&mut p.raw)?;
        decode_be(&p.raw, &mut p.scratch);

        p.next_file_row += 1;
        let channel = match p.selected {
            Some(k) => k,
            None => (file_row / u64::from(p.height)) as u32,
        };
        Ok(Some(ChunkMeta {
            channel,
            start: narrow(dest_start, "chunk destination offset")?,
            len: p.width as usize,
        }))
    }

    pub(crate) fn scratch(&self, len: usize) -> SampleSlice<'_> {
        let empty = SampleSlice::U8(&[]);
        let Some(p) = self.pixels.as_ref() else {
            return empty;
        };
        slice_samples(&p.scratch, len)
    }
}

// ------------------------------------------------------------------ header reading

fn skip_data_unit<S: Source>(hdu: &Hdu, src: &mut S, limits: &Limits) -> Result<()> {
    match data_unit_size(&hdu.keywords, &hdu.sizing, hdu.xtension.is_none()) {
        UnitSize::Bytes(n) => {
            if src.position() < hdu.data_start {
                src.skip(hdu.data_start - src.position(), limits)?;
            }
            if n > 0 {
                src.skip(n, limits)?;
            }
            Ok(())
        }
        UnitSize::Unsizable(why) => Err(Error::malformed(format!(
            "cannot size the data unit of the extension at offset {}: {why}",
            hdu.data_start
        ))),
    }
}

/// Read one more header unit, or `None` at end of source.
fn read_next_hdu<S: Source>(src: &mut S, limits: &Limits) -> Result<Option<Hdu>> {
    let mut first = [0u8; BLOCK];
    let mut filled = 0usize;
    while filled < BLOCK {
        let got = src.read_some(&mut first[filled..])?;
        if got == 0 {
            break;
        }
        filled += got;
    }
    if filled == 0 {
        return Ok(None);
    }
    if filled < BLOCK {
        return Err(Error::malformed(format!(
            "truncated header block at offset {}: {filled} of {BLOCK} bytes before the \
             source ended",
            src.position() - filled as u64
        )));
    }

    let region = read_header_region_from(&first, src, limits)?;
    let keywords = fold_cards(
        &region,
        KeywordOrigin::Image,
        limits.fits_header_cards,
        limits.keyword_value_bytes,
    )?;
    let xtension = keyword_value(&keywords, "XTENSION")
        .map(|v| v.trim().to_owned())
        .ok_or_else(|| {
            Error::malformed(format!(
                "the header unit ending at offset {} carries no XTENSION card",
                src.position()
            ))
        })?;
    Ok(Some(Hdu {
        sizing: Sizing::read(&keywords),
        keywords: keywords.into(),
        data_start: src.position(),
        xtension: Some(xtension),
    }))
}

fn read_header_region<S: Source>(
    signature: &[u8; 8],
    src: &mut S,
    limits: &Limits,
) -> Result<Vec<u8>> {
    let mut first = [0u8; BLOCK];
    first[..8].copy_from_slice(signature);
    src.read_exact(&mut first[8..])?;
    read_header_region_from(&first, src, limits)
}

/// Read 2880-byte blocks until one contains `END`, bounded by the header-byte cap.
///
/// FITS has no declared header length to bound this, and over a pipe there is no file length
/// either, so without the cap the keyword list grows until the process dies.
fn read_header_region_from<S: Source>(
    first: &[u8; BLOCK],
    src: &mut S,
    limits: &Limits,
) -> Result<Vec<u8>> {
    // By reference: a block passed by value is copied onto this frame and then again into the
    // `Vec` below, once per HDU header the walk reads.
    let mut region = Vec::from(*first);
    while !block_has_end(&region[region.len() - BLOCK..]) {
        if region.len() as u64 + BLOCK as u64 > limits.fits_header_bytes {
            return Err(Error::limit(format!(
                "FITS header length: no END card within {} bytes",
                limits.fits_header_bytes
            )));
        }
        let mut next = [0u8; BLOCK];
        src.read_exact(&mut next)?;
        region.extend_from_slice(&next);
    }
    Ok(region)
}

fn reorigin(keywords: &[Keyword], origin: KeywordOrigin) -> Vec<Keyword> {
    keywords
        .iter()
        .cloned()
        .map(|mut k| {
            k.origin = origin;
            k
        })
        .collect()
}

// ------------------------------------------------------------------ sample decode

/// FITS pixel data is big-endian two's-complement, always.
///
/// The format carries no attribute to read and no default to infer, so this is pinned for the
/// same reason XISF's little-endian default is: getting it wrong corrupts every sample
/// silently rather than raising an error.
/// `raw` is one row, sized by the caller from the same geometry that sized `out`, so a short
/// `raw` is this crate's arithmetic contradicting itself rather than anything a file can cause.
/// The row is therefore taken whole up front — `chunks_exact` over a slice of exactly the
/// needed length — instead of the per-sample `get(..) else break` that stood here, which
/// truncated silently and left the tail of the row at whatever `Samples::zeroed` put there.
/// Fabricating zero pixels is the silent repair § The organizing principle refuses, and the
/// panic on the slice below is the same answer `slice_samples` and the XISF row decoder give
/// to the identical class of failure.
fn decode_be(raw: &[u8], out: &mut Samples) {
    macro_rules! fill {
        ($v:expr, $w:expr, $conv:expr) => {{
            let row = &raw[..$v.len() * $w];
            for (dst, bytes) in $v.iter_mut().zip(row.chunks_exact($w)) {
                let mut b = [0u8; $w];
                b.copy_from_slice(bytes);
                *dst = $conv(b);
            }
        }};
    }
    // Matching on the destination alone is what removes the "sample format disagrees with
    // the buffer" arm: there is no such state to handle, so there is no panic to write.
    match out {
        Samples::U8(v) => {
            let n = v.len();
            v.copy_from_slice(&raw[..n]);
        }
        Samples::U16(v) => fill!(v, 2, u16::from_be_bytes),
        Samples::U32(v) => fill!(v, 4, u32::from_be_bytes),
        Samples::U64(v) => fill!(v, 8, u64::from_be_bytes),
        Samples::I16(v) => fill!(v, 2, i16::from_be_bytes),
        Samples::I32(v) => fill!(v, 4, i32::from_be_bytes),
        Samples::I64(v) => fill!(v, 8, i64::from_be_bytes),
        Samples::F32(v) => fill!(v, 4, f32::from_be_bytes),
        Samples::F64(v) => fill!(v, 8, f64::from_be_bytes),
    }
}
