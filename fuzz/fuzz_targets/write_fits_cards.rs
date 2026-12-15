//! Keyword tuples on a FITS target: card rendering alone, deeper than `write_structured` gets
//! per second. The oracle is `astroframe_fuzz::write::write_fits_cards`.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    astroframe_fuzz::write::write_fits_cards(data);
});
