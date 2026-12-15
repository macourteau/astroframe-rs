# How we would like patches made

## Size and scope of a fix

- The smallest change that keeps the public API. No refactoring beside the fix, no renamed
  items, no new dependency.
- Fix the class where one helper owns it: a size check belongs where the size is computed, and
  every caller of that helper gets it.
- Allocation fixes share memory, or size by the occurrence's own bytes, rather than raising a
  cap, `ALLOC_MULTIPLE` or `WRITE_MULTIPLE`. No per-occurrence allocation may be sized by a cap.
- Do not touch `src/normalize.rs`'s arithmetic to fix something elsewhere; its shape is
  deliberate (`docs/intentional-patterns.md`).

## What the patch must say

Decoded bits, what a reread of written output reports, and a plan's verdict are public API.
State explicitly whether the patch changes, for any input or document that worked before:

- a decoded sample, a normalized value, an error class or a granularity;
- what a reread of written output reports (a sample bit, a keyword or property tuple, an
  attribute);
- a plan's verdict: what is refused, a finding's `Effect` or `Cause`, a finding added or removed,
  their order, a refusal's class.

Any of these is a breaking change in this crate's versioning. Do not bump the version in
`Cargo.toml` or edit `CHANGELOG.md`; the maintainer does both.

## Tests

- Add the regression test next to the existing tests for the area: `adversarial.rs`,
  `fits_caps.rs`, `xml_guards.rs`, `bombs.rs`, `header_alloc.rs`, `peak_memory.rs`,
  `property_block_alloc.rs` and `property_block_fetch.rs` on the read side; `write_caller_text.rs`,
  `write_sizes.rs`, `write_validation.rs`, `writer.rs` and `query_and_write.rs` on the write side.
- Fixtures are built byte by byte in the test source; samples are compared with
  `f32::to_bits()`.
- A patch to a guarantee pinned in `tests/COVERAGE.md` updates that map.

## Code style

- `cargo fmt --all` and `cargo clippy --locked --all-targets -- -D warnings` pass, and so does
  `RUSTDOCFLAGS='-D warnings' cargo doc --no-deps`. Every public item has documentation.
- `#![forbid(unsafe_code)]` stays. Size arithmetic is checked `u64`, narrowed once at the
  allocation through `limits::narrow`.
- Comments explain why, not what. Write as if the code has always been this way: no "new",
  "now" or "fixed" in comments or docs.
- Error paths return the class the design document names for that step (`Malformed`,
  `LimitExceeded`, `Unsupported`, `InvalidRequest`, `ChecksumMismatch`, `Io`); never a panic.

## Commit message

- Conventional-commit prefix (`fix:`), subject in the imperative, under 72 characters, naming
  the module. The body states the root cause and the answer to the three questions above.
