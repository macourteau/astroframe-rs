# How we would like reports written

`threat_model.md` beside this file sets scope and severity. This file only says what a report
should contain and how it should read.

## What every report states

- The version or commit, and the feature set (`read`, `write`, `fits`, `xisf`, `checksum`,
  `libzstd`) it was found under, plus every other feature set it reaches.
- The entry point. On the read side: `open`, `seekable` or `sequential`; tier 2 or tier 3;
  `select_channel` and `set_bounds` if used; `read_property_block(s)` for a property block. On
  the write side: how the `Document` was built (`push_header` or `from_header` from a frame, or
  stated by the program), the target format, the `WriteOptions` that matter, `Conformance`, and
  `sequential`, `seekable` or `create`.
- The `Limits` in force, default or tightened, by field.
- Debug and release behaviour. The test profile has overflow checks on, so say what a release
  build does at the same point (wraparound, a later error, a wrong value).
- Expected versus observed, and the clause the observation falsifies: an invariant (I4, I5, W1 to
  W5), a cap, the validation order, or a section of the design document.
- The root cause, with file and line.

## The reproducer

- A Rust integration test under `tests/` that builds the input byte by byte in the test source
  with the `tests/common` builders. Never a binary blob, never a real-world frame: real frames
  carry observatory coordinates, and CI greps fixtures for `SITELAT`, `LAT-OBS`, `OBSGEO-*` and
  `Observation:Location:*`. A fuzz artifact may accompany the test but does not replace it.
- It fails on the reported commit and names what it asserts. Pixel comparisons use
  `f32::to_bits()` (`common::assert_same_bits`), never `==`, which accepts `-0.0 == 0.0`.
- An allocation claim measures with `common::alloc` inside one `#[test]`, states the bound it
  exceeds and by how much, and makes repeated elements distinct so that it measures the code and
  not a memo (`docs/intentional-patterns.md`).

## Style

- One root cause per report. Several entry points or feature sets reaching it belong in the same
  report, listed.
- Plain prose and the test source. No speculation about exploitability beyond what the
  reproducer shows; say what was not tried.
- Start the title with the module (`xisf/fetch`, `fits/cards`, `write/plan`, ...).
