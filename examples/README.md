# Examples

Two ladders, simplest first. The reading programs each take a frame path on the command line
and work on both FITS and XISF — that is the point of most of them. The writing programs
continue the numbering at `08`. Three of them take a frame, and those are the ones that connect
the halves: `10_streamed_copy` copies it, `11_converters` plans writes of it, and `convert`, the
converter tool, takes any number of frames to the other format. The rest build
what they write and need no frame; `09_lossless_query` writes nothing at all.

```sh
cargo run --release --example 01_header -- /path/to/frame.fits
```

The files are in `examples/read/` and `examples/write/`, one program each. Cargo discovers
examples in `examples/` itself and not a level down, so every file has an `[[example]]` table in
`Cargo.toml` naming its path and the direction it needs: `read` for `01` to `07`, `write` for
`08`, `09` and `12` to `14`, and both for `10`, `11` and `convert`, which read a frame and write one. A
table names a direction and never a format: with a format compiled out, a plan for it is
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
| `08_write_image` | **Start here for writing.** One `ImageSpec` built by hand, a `Document` from it with `From`, the three kinds of keyword, and `write_file` to FITS and XISF from the one description. Each `WriteReport` is printed, and the `U16` image goes to FITS as `BITPIX = 16` under the sign flip without being asked. Takes an optional output stem. |
| `09_lossless_query` | Ask before writing, with no sink in the file: a float image for XISF with no `bounds` (refused, and the finding names both corrections), the same with `bounds`, and an image with properties for FITS (not refused, not metadata-lossless, each loss listed). Then the four losslessness predicates, `require_lossless` turning the third into an error, and `residency` for both sink kinds. |
| `10_streamed_copy` | A same-format copy that holds no image: headers into a `Document`, property blocks fetched with `read_property_blocks` over each list, then a second reader whose chunks go to `write_at`. Prints the `residency` the plan promised for each kind of sink and writes to a discarding sink unless given a path, which must not exist yet. |
| `11_converters` | Policy lives in a converter. Three metadata converters on one options value per target: a property-to-keyword mapper, a supplier of `bounds` for a float image, and an `IMAGETYP` to `image_type` mapper. Prints the `Converted` findings with the converter behind each, a counter showing each ran once per plan, then the same plans with none attached. |
| `12_multi_image` | Images of different geometry and sample format in one `Document`, with keywords and properties of its own. `Writer::image_index` and `remaining` drive the loop. The FITS layout that follows from the document, and the same document under `FitsLayout::Extensions`. |
| `13_xisf_codecs` | The XISF options as a table: each codec with and without shuffling, a level, a subblock size, a checksum, big-endian, `Normal` storage and an embedded block. Prints `ImageReport::compression()` and `stored_bytes()` for a smooth image and for noise that no codec shortens. With `libzstd` off the zstd rows print the `Cause::Build` refusal. |
| `14_sample_hooks` | `SampleConverter::normalize()` on a synthetic image, with a `SampleObserver` that reports the extent of the samples before and after and is read once `finish` has returned. The report shows the image as converted and not sample-lossless. |
| `convert` | A converter tool worth using, and the proof that the pieces compose: `convert FRAME... --to fits\|xisf [options]`, with `--help` for the options. Each input is described from its headers, its property blocks fetched one by one, planned with one options value, checked against the output rules, and only then written, under a temporary name that is synced and renamed. Exits 0 when every input converted, 1 when one was skipped, 2 for a wrong command line and 3 when the operating system failed. |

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
  a file exists, and a loss is listed with its item and its cause. `residency` is to a writer
  what `granularity()` is to a reader: what the write holds, asked first.
- **Policy is the caller's, and it lives in a converter.** Deciding what a property FITS cannot
  hold should become, or what range a float image has, is a statement about the caller's data.
  `11` attaches it as a named closure, and the plan reports each change with the name.
- **A copy is three calls, in order.** The description, then the block values, then the
  samples: the document is complete before the first byte is written, and `10` shows it.

## CI, and what is not in it

CI compiles them with `-D warnings` on every push, and `cargo test` builds every example
whose features are on. That is a compile-time contract on the public surface: a doc comment
cannot call a method, so an example is where renaming an API it demonstrates fails.

CI does not *run* the reading examples, because running them needs a frame, and real frames
are not in the repository. The writing examples that build what they write need none, and
`cargo test` runs them (`tests/write_examples.rs`), and runs `10` and `11` over a frame it
builds. So a reading example can compile and still be wrong the moment it meets a real file,
and the half of the contract that catches that is maintainer-local:

```sh
ASTROFRAME_CORPUS=/path/to/corpus tools/run-examples.sh
```

It builds the examples, picks a spread of frames from the corpus, runs every example that takes
a frame over all of them, runs each that does not once with its output in a temporary
directory, and grades the exit status. With the variable unset it skips and exits 0, which is the
same arrangement the `#[ignore]`d tests in `tests/corpus.rs` use — and, for the same reason, no
CI lane may set it.

The bar is a clean exit rather than the printed text. Pinning the output would mean committing
fixtures that encode real frame metadata, which is what the corpus rule exists to prevent. A
refusal is not a failure either: a corpus of real files contains frames that are *supposed* to
be refused, so the runner counts and prints those, fails on a panic or an abort, and fails an
example that never once succeeded.
