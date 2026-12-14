//! The stable half of the `copy_lenient` fuzz target: its oracle, included by path from the
//! fuzz crate, run over every committed seed and crash artifact of the target. Criterion 58,
//! *A same-format copy drops nothing but the listed exceptions*, is then asserted on every push
//! and not only when the nightly lane runs, and a crash once fixed and committed stays fixed.

#![cfg(all(
    feature = "read",
    feature = "write",
    any(feature = "fits", feature = "xisf")
))]

#[path = "../fuzz/src/copy_lenient.rs"]
mod copy_lenient;

use astroframe::{DecodeOptions, EqualLengthSubblocks, Limits};
use copy_lenient::{Copied, check};

/// `fuzz/src/lib.rs`'s `options()`: its limits, and the subblock reading the last byte picks.
/// An XISF read meets the codec and property-block caps beside the geometry pair, so each is
/// restated.
fn options(data: &[u8]) -> DecodeOptions {
    let mut limits = Limits::default();
    limits.total_samples = 1 << 18;
    limits.decoded_output_bytes = 1 << 20;
    limits.zstd_window_bytes = 1 << 20;
    limits.property_block_bytes = 1 << 18;
    limits.property_blocks_total_bytes = 1 << 19;
    let reading = match data.last() {
        Some(byte) if byte & 1 == 1 => EqualLengthSubblocks::TryDecompress,
        _ => EqualLengthSubblocks::Uncompressed,
    };
    DecodeOptions::from(limits).with_equal_length_subblocks(reading)
}

#[test]
fn every_copy_lenient_seed_copies_as_criterion_58_states() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("fuzz");
    let mut copied = 0;
    let mut xisf = 0;
    let mut replayed = 0;
    let mut with_blocks = 0;
    let mut non_char = 0;
    for dir in ["corpus/copy_lenient", "artifacts/copy_lenient"] {
        let Ok(entries) = std::fs::read_dir(root.join(dir)) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let bytes = std::fs::read(&path).expect("reads a seed");
            let outcome = check(&bytes, &options(&bytes));
            println!("{}: {outcome:?}", path.display());
            // An image attribute holding U+0001 refuses the copy, and that is its one refusal.
            if path.ends_with("xisf-copy-non-char-attribute") {
                assert_eq!(outcome, Copied::Refused(1), "{}", path.display());
                non_char += 1;
            }
            if let Copied::Positions {
                blocks, left_out, ..
            } = outcome
            {
                copied += 1;
                xisf += usize::from(bytes.starts_with(b"XISF0100"));
                // The fixture of criterion 58 holding the block rows: every block fetched.
                if path.ends_with("xisf-copy-lenient-rules") {
                    assert_eq!(blocks, 10, "{}", path.display());
                    with_blocks += 1;
                }
                // Only the identifier and the keyword value holding U+0001 are left out: the
                // two comments holding it are dropped alone, which the oracle grades.
                if path.ends_with("xisf-copy-non-char-identifier") {
                    assert_eq!(left_out, 2, "{}", path.display());
                    non_char += 1;
                }
            }
            replayed += 1;
        }
    }
    assert!(replayed > 0, "no seed under fuzz/corpus/copy_lenient");
    assert!(copied > 0, "no seed reached a copy");
    assert!(
        !cfg!(feature = "xisf") || xisf > 0,
        "no XISF seed reached a copy"
    );
    assert!(
        !cfg!(feature = "xisf") || with_blocks == 1,
        "the block rows' fixture did not reach a copy"
    );
    assert!(
        !cfg!(feature = "xisf") || non_char == 2,
        "the fixtures of text outside Char were not both graded"
    );
}
