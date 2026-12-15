//! A converter tool's pipeline on arbitrary bytes: every position described with `push_header`
//! and its property blocks fetched, under the fuzz `Limits`, then planned for both targets,
//! written and reread. The oracle is `astroframe_fuzz::write::transcode`: the read half within
//! `ALLOC_MULTIPLE`, the write half within `WRITE_MULTIPLE`, no `InvalidRequest` from a file,
//! and criterion 27 on each write.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    astroframe_fuzz::write::transcode(data);
});
