//! A FITS or XISF file the reader accepts, copied to its own format under `Lenient` and
//! reread: criterion 58, *A same-format copy drops nothing but the listed exceptions*. The
//! oracle is `astroframe_fuzz::copy_lenient::check`, which bounds the read half by the
//! property-block bound and the geometry each read sizes from, and the write half by
//! `WRITE_MULTIPLE` against the plan's predicted output.
#![no_main]

use astroframe_fuzz::copy_lenient::check;
use astroframe_fuzz::options;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    check(data, &options(data));
});
