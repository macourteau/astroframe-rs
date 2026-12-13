//! The property-block fetch: every block-valued property each header reports, fetched through
//! a seekable and then a forward-only source.
//!
//! The two sources reach different parts of the fetch. A seekable source checks an attachment
//! against the source's length and serves any order; a forward-only one serves an attachment
//! only ahead of its cursor, reaching it by read-and-discard, and refuses one behind it. Each
//! walk is its own reader with its own total, so each is measured against the bound on its own.
#![no_main]

use astroframe_fuzz::{
    assert_within, fetch_every_block, options, property_blocks_bound, start_counting,
};
use libfuzzer_sys::fuzz_target;

/// A `Read` with no `Seek`, so the reader takes the sequential source.
struct Forward<'a> {
    data: &'a [u8],
    at: usize,
}

impl std::io::Read for Forward<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = (self.data.len() - self.at).min(buf.len());
        buf[..n].copy_from_slice(&self.data[self.at..self.at + n]);
        self.at += n;
        Ok(n)
    }
}

fuzz_target!(|data: &[u8]| {
    let run = start_counting();
    if let Ok(mut reader) = options(data).seekable(std::io::Cursor::new(data)) {
        fetch_every_block(&mut reader);
    }
    assert_within(
        &run,
        property_blocks_bound(data.len()),
        "xisf_property_blocks (seekable)",
        data.len(),
    );

    let run = start_counting();
    if let Ok(mut reader) = options(data).sequential(Forward { data, at: 0 }) {
        fetch_every_block(&mut reader);
    }
    assert_within(
        &run,
        property_blocks_bound(data.len()),
        "xisf_property_blocks (forward-only)",
        data.len(),
    );
});
