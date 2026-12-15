//! Keywords, properties and attributes built from arbitrary text, planned under `Lenient` for
//! each target, written and reread: criterion 57, *The lenient predicates are the reader's*.
//! The oracle is `astroframe_fuzz::write::write_lenient`.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    astroframe_fuzz::write::write_lenient(data);
});
