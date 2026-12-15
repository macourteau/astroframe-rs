//! Sample bytes, with the XISF block settings taken from the last bytes: byte order, the flip,
//! interleaving, shuffle, every `Subblocks` value, each encoder and level, and the raw fallback.
//! The oracle is `astroframe_fuzz::write::write_xisf_block`.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    astroframe_fuzz::write::write_xisf_block(data);
});
