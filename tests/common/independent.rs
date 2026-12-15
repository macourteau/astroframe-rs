//! Criterion *Differential FITS check, for writing*: `fitsrs`, a dev-dependency used as a black
//! box through its public API alone, reads a FITS file the writer wrote, and what it sees is
//! compared with the expectation the test states.
//!
//! The expectation is one entry per HDU, in file order: `None` for a data-less primary, and for
//! an image the samples as stored, which for unsigned input the caller computes with
//! [`Native::flipped`], the integer flip, never through the crate. `fitsrs` applies no scaling,
//! so what it returns is the stored integers themselves. This file calls no reader of this
//! crate, so a suite built without `read` runs it.

#![allow(dead_code)] // each integration test binary uses a different subset

use std::io::Cursor;

use fitsrs::{Fits, HDU, Pixels};

use super::roundtrip::{Native, assert_same_samples};

/// What `fitsrs` reports of one HDU: its kind, its data unit's offset and length, and its
/// samples.
#[derive(Debug)]
pub struct Seen {
    pub extension: bool,
    pub offset: u64,
    pub length: u64,
    pub samples: Native,
}

/// Every HDU `fitsrs` reads from `bytes`, in file order, or its error.
pub fn fitsrs_hdus(bytes: &[u8]) -> Result<Vec<Seen>, String> {
    let mut list = Fits::from_reader(Cursor::new(bytes.to_vec()));
    let mut seen = Vec::new();
    while let Some(hdu) = list.next() {
        let hdu = hdu.map_err(|e| format!("HDU {}: {e}", seen.len()))?;
        let (extension, image) = match hdu {
            HDU::Primary(image) => (false, image),
            HDU::XImage(image) => (true, image),
            other => return Err(format!("HDU {}: not an image: {other:?}", seen.len())),
        };
        let offset = image.get_data_unit_byte_offset();
        let length = image.get_data_unit_byte_size();
        let samples = match list.get_data(&image).pixels() {
            Pixels::U8(it) => Native::U8(it.collect()),
            Pixels::I16(it) => Native::I16(it.collect()),
            Pixels::I32(it) => Native::I32(it.collect()),
            Pixels::I64(it) => Native::I64(it.collect()),
            Pixels::F32(it) => Native::F32(it.map(f32::to_bits).collect()),
            Pixels::F64(it) => Native::F64(it.map(f64::to_bits).collect()),
        };
        seen.push(Seen {
            extension,
            offset,
            length,
            samples,
        });
    }
    Ok(seen)
}

/// `fitsrs` reads `bytes` as exactly the HDUs `want` names: the count, the kind of each (the
/// first the primary, every later one an extension), each data unit's length (the stored
/// samples' bytes, zero for a data-less primary, the fill not counted) at an offset on a
/// 2880-byte boundary, and each image's stored samples bit for bit.
#[track_caller]
pub fn assert_fitsrs_reads(bytes: &[u8], want: &[Option<Native>], what: &str) {
    let seen = fitsrs_hdus(bytes).unwrap_or_else(|e| panic!("{what}: fitsrs: {e}"));
    assert_eq!(
        seen.len(),
        want.len(),
        "{what}: fitsrs sees another HDU count"
    );
    for (h, (seen, want)) in seen.iter().zip(want).enumerate() {
        let what = format!("{what}: fitsrs, HDU {h}");
        assert_eq!(seen.extension, h > 0, "{what}: the HDU kind");
        assert_eq!(seen.offset % 2880, 0, "{what}: the data unit's offset");
        match want {
            None => {
                assert_eq!(seen.length, 0, "{what}: a data-less primary has data");
                assert!(
                    seen.samples.is_empty(),
                    "{what}: samples in a data-less primary"
                );
            }
            Some(want) => {
                let width = want.format().bytes() as u64;
                assert_eq!(seen.length, want.len() as u64 * width, "{what}: the length");
                assert_same_samples(seen.samples.clone(), want.clone(), &what);
            }
        }
    }
}

/// The samples a FITS file stores for `supplied`: the integer flip for unsigned input, the
/// samples themselves otherwise.
pub fn stored(supplied: &Native) -> Native {
    match supplied {
        Native::U16(_) | Native::U32(_) | Native::U64(_) => supplied.flipped(),
        other => other.clone(),
    }
}
