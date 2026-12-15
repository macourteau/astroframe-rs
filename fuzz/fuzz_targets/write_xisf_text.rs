//! Keyword and property tuples and attribute values on an XISF target: the XML emitter and its
//! escaper. The oracle is `astroframe_fuzz::write::write_xisf_text`, which finds a text field
//! the emitter writes and the plan does not bound.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    astroframe_fuzz::write::write_xisf_text(data);
});
