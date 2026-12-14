//! A description only a caller could build, decoded from the input by the hand-written cursor
//! of `astroframe_fuzz::input`: any sample format and scaling bits, any `bounds`, text of every
//! shape, small `Limits`, converters interpreted from the input, run lengths, misuse between
//! runs, and a sink that fails at a chosen byte. The oracle is
//! `astroframe_fuzz::write::write_structured`.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    astroframe_fuzz::write::write_structured(data);
});
