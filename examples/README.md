# Examples

Two ladders, simplest first. The reading programs each take a frame path on the command line
and work on both FITS and XISF — that is the point of most of them. The writing programs
continue the numbering; `09_lossless_query` takes no argument and writes nothing.

```sh
cargo run --release --example 01_header -- /path/to/frame.fits
```

The files are in `examples/read/` and `examples/write/`, one program each. Cargo discovers
examples in `examples/` itself and not a level down, so every file has an `[[example]]` table in
`Cargo.toml` naming its path and the direction it needs: `read` for `01` to `07`, `write` for
`09`. A table names a direction and never a format: with a format compiled out, a plan for it is
refused with `Cause::Build`, and the example prints that finding and stops. A file with no table
would never be built, and a check fails on one.

Build `--release` for anything that touches pixels. The debug profile decodes megapixel frames
slowly enough to be misleading about this crate's speed.

| | What it shows |
| --- | --- |
| `01_header` | **Start here.** Tier 1: format, geometry, sample format, bounds, streaming granularity, and the facts the file spelled out — reading no pixel byte. Walks every image position and reports declined ones instead of failing. |
| `02_read_image` | Tier 2: a whole image as normalized `f32`, reusing one buffer across frames. Handles the frame that has no representable range rather than dying on it. |
| `03_native_samples` | The file's own integers, no normalization. This is the path that reads *every* file, including the ones tier 2 refuses. |
| `04_metadata` | Keywords and properties, and the exact-match lookup that does not case-fold. |
| `05_streaming` | Tier 3: chunked delivery, `Reader::normalizer` plus `Chunk::normalize_into` to assemble normalized `f32` from chunks, and `Reader::sequential` over a pipe. Reads `granularity()` first to decide whether streaming buys anything, and on a file checks the assembled buffer against `read_image_into` bit for bit. |
| `06_untrusted` | `Limits` through `DecodeOptions`, and the error classes — the shape to use for input you did not produce. |
| `07_channels_and_bounds` | `select_channel`, and `set_bounds` as the escape hatch for a frame whose range the file does not state. |
| `09_lossless_query` | Ask before writing, with no sink in the file: a float image for XISF with no `bounds` (refused, and the finding names both corrections), the same with `bounds`, and an image with properties for FITS (not refused, not metadata-lossless, each loss listed). Then the four losslessness predicates, `require_lossless` turning the third into an error, and `residency` for both sink kinds. |

## What they are trying to teach

- **Report, don't interpret.** The crate hands back what the file said, in the file's spelling.
  A `DATE-OBS` is the text on the card, and a `RowOrder` prints as `BOTTOM-UP` because that is
  what a consumer re-emitting the fact writes. Policy — autostretching, blank masking, choosing
  a range for a frame that declares none — lives in your code, which is why `07` implements the
  autostretch itself rather than asking the crate for one.
- **A decline is not an error.** A position this version will not read reports a class and a
  sentence, and the rest of the file still walks. Treating it as a failure throws away the
  images that do decode. Every example checks `decline_reason()` before the geometry.
- **The `Option`s are real.** Past `decline_reason()` the geometry is present; before it it may
  not be. None of them is an `unwrap` waiting to happen — `current_header()` is a `Result` for
  the one case a walk cannot reach, and `geometry()` is one `Option` because the three axes
  move as a unit. Where an `Option` means "the file was silent", `01` prints nothing rather
  than printing `None`: a FITS frame has no `orientation` to report, and that is not a defect.
- **Ask before you decode.** `granularity()` says how much of the input must be held before any
  sample comes out, and `bounds()` says whether normalized output exists at all — both before a
  pixel is read.
- **`Limits` is the knob for hostile input.** The defaults are sized for frames you produced.
  `06` shows which ones matter and why.
- **The writer writes what the caller states, and says what it cannot.** `plan` answers before
  a file exists, and every loss is listed with its item and its cause. `residency` is to a
  writer what `granularity()` is to a reader: what the write holds, asked first.

## CI, and what is not in it

CI compiles them with `-D warnings` on every push. That is a compile-time
contract on the public surface: nothing else in the pipeline fails when an API an example
demonstrates gets renamed, because `cargo test` does not build examples and a doc comment
cannot call a method.

CI does not *run* the reading examples, because running them needs a frame, and real frames
are not in the repository. `09_lossless_query` needs none and takes no argument, so the corpus
sweep below leaves it out; it runs as `cargo run --example 09_lossless_query`. So a reading
example can compile and still be wrong the moment it meets a file, and the half of the contract
that catches that is maintainer-local:

```sh
ASTROFRAME_CORPUS=/path/to/corpus tools/run-examples.sh
```

It builds the examples, picks a spread of frames from the corpus, runs every example over all
of them, and grades the exit status. With the variable unset it skips and exits 0, which is the
same arrangement the `#[ignore]`d tests in `tests/corpus.rs` use — and, for the same reason, no
CI lane may set it.

The bar is a clean exit rather than the printed text. Pinning the output would mean committing
fixtures that encode real frame metadata, which is what the corpus rule exists to prevent. A
refusal is not a failure either: a corpus of real files contains frames that are *supposed* to
be refused, so the runner counts and prints those, fails on a panic or an abort, and fails an
example that never once succeeded.
