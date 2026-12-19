# Examples

There are two sets of programs, each ordered simplest first. The reading programs, `01` to `07`,
each take a frame path on the command line and work on both FITS and XISF. The writing programs
continue the numbering at `08`. Two of those take a frame: `10_streamed_copy` copies it, and
`11_converters` plans writes of it. The rest build what they write and need no frame;
`09_lossless_query` writes nothing at all.

`astroframe convert`, in [`cli/`](https://github.com/macourteau/astroframe-rs/tree/main/cli), is a
complete program built from these pieces, and the last row below. It is a command that users
install, so it is a crate of its own and not a cargo example:

```sh
cargo run --release --manifest-path cli/Cargo.toml -- convert /path/to/frame.fits --to xisf
```

The others run by name:

```sh
cargo run --release --example 01_header -- /path/to/frame.fits
```

Build `--release` for anything that touches pixels. The debug profile decodes megapixel frames
slowly enough to be misleading about this crate's speed.

| | What it shows |
| --- | --- |
| `01_header` | **Start here.** Tier 1: format, geometry, sample format, bounds, streaming granularity, and the facts the file spelled out, all without reading a pixel byte. Walks every image position and reports declined ones instead of failing. |
| `02_read_image` | Tier 2: a whole image as normalized `f32`, reusing one buffer across frames. Handles the frame that has no representable range. |
| `03_native_samples` | The file's own integers, no normalization. This is the path that reads *every* file, including the ones tier 2 refuses. |
| `04_metadata` | Keywords and properties, and the exact-match lookup that does not case-fold. |
| `05_streaming` | Tier 3: chunked delivery, `Reader::normalizer` plus `Chunk::normalize_into` to assemble normalized `f32` from chunks, and `Reader::sequential` over a pipe. Reads `granularity()` first to decide whether streaming buys anything, and on a file checks the assembled buffer against `read_image_into` bit for bit. |
| `06_untrusted` | `Limits` through `DecodeOptions`, and the error classes: the pattern to follow for input you did not produce. |
| `07_channels_and_bounds` | `select_channel`, and `set_bounds` as the escape hatch for a frame whose range the file does not state. |
| `08_write_image` | **Start here for writing.** One `ImageSpec` built by hand, a `Document` from it with `From`, the three kinds of keyword, and `write_file` to FITS and XISF from the one description. Each `WriteReport` is printed, and the `U16` image goes to FITS as `BITPIX = 16` under the sign flip without being asked. Takes an optional output stem. |
| `09_lossless_query` | Ask before writing, with no sink in the file: a float image for XISF with no `bounds` (refused, and the finding names both corrections), the same with `bounds`, and an image with properties for FITS (not refused, not metadata-lossless, each loss listed). Then the four losslessness predicates, `require_lossless` turning the third into an error, and `residency` for both sink kinds. |
| `10_streamed_copy` | A same-format copy that holds no image: headers into a `Document`, property blocks fetched with `read_property_blocks` over each list, then a second reader whose chunks go to `write_at`. Prints the `residency` the plan promised for each kind of sink and writes to a discarding sink unless given a path, which must not exist yet. |
| `11_converters` | Policy lives in a converter. Three metadata converters on one options value per target: a property-to-keyword mapper, a supplier of `bounds` for a float image, and an `IMAGETYP` to `image_type` mapper. Prints the `Converted` findings with the converter behind each, a counter showing each ran once per plan, then the same plans with none attached. |
| `12_multi_image` | Images of different geometry and sample format in one `Document`, with keywords and properties of its own. `Writer::image_index` and `remaining` drive the loop. The FITS layout that follows from the document, and the same document under `FitsLayout::Extensions`. |
| `13_xisf_codecs` | The XISF options as a table: each codec with and without shuffling, a level, a subblock size, a checksum, big-endian, `Normal` storage and an embedded block. Prints `ImageReport::compression()` and `stored_bytes()` for a smooth image and for noise that no codec shortens. With `libzstd` off the zstd rows print the `Cause::Build` refusal. |
| `14_sample_hooks` | `SampleConverter::normalize()` on a synthetic image, with a `SampleObserver` that reports the extent of the samples before and after and is read once `finish` has returned. The report shows the image as converted and not sample-lossless. |
| [`cli/src/convert.rs`](https://github.com/macourteau/astroframe-rs/blob/main/cli/src/convert.rs) | Reading and writing together: frames from FITS to XISF and back. A header pass into a `Document`, each property block fetched on its own, so that one unreadable block leaves the rest carried, and one `WriteOptions` that plans every input. Then a temporary file, a second reader whose chunks go to `write_at`, a sync and a rename. The comment at the top of the file lists the steps. |

## What they are trying to teach

### Reading

The crate reports and does not interpret. It hands back what the file said, in the file's
spelling: a `DATE-OBS` is the text on the card, and a `RowOrder` prints as `BOTTOM-UP` because
that is what a consumer re-emitting the fact writes. Autostretching, blank masking and choosing a
range for a frame that declares none are policy, and policy lives in your code. That is why `07`
implements the autostretch itself.

A decline is not an error. A position this version will not read reports a class and a sentence,
and the rest of the file still walks. If you treat it as a failure, you throw away the images
that do decode. Every example checks `decline_reason()` before the geometry.

Handle the `Option`s; none of them is an `unwrap` waiting to happen. Past `decline_reason()` the
geometry is present, and before it the geometry may not be. `geometry()` is one `Option` because
the three axes move as a unit, and `current_header()` is a `Result` for the one case a walk
cannot reach. Where an `Option` means "the file was silent", `01` prints nothing: a FITS frame
has no `orientation` to report, and that is not a defect.

Ask before you decode. Before a pixel is read, `granularity()` says how much of the input must be
held before any sample comes out, and `bounds()` says whether normalized output exists at all.

Use `Limits` for hostile input. The defaults are sized for frames you produced. `06` shows which
ones matter and why.

### Writing

The writer writes what the caller states, and says what it cannot. `plan` answers before a file
exists, and a loss is listed with its item and its cause. `residency` is to a writer what
`granularity()` is to a reader: it says what the write holds, before you start.

Policy is the caller's, and it lives in a converter. Deciding what a property FITS cannot hold
should become, or what range a float image has, is a statement about your data. `11` attaches
each decision as a named closure, and the plan reports each change with the name.

A copy is three calls, in order: the description, then the block values, then the samples. The
document is complete before the first byte is written, as `10` shows.

## How the files are organized

The files are in `examples/read/` and `examples/write/`, one program each. Cargo discovers
examples in `examples/` itself and not a level down, so every file has an `[[example]]` table in
`Cargo.toml` naming its path and the direction it needs: `read` for `01` to `07`, `write` for
`08`, `09` and `12` to `14`, and both for `10` and `11`, which read a frame and describe a write
of it. A file with no table would never be built, and a check fails on one.

A table names a direction and never a format. With a format compiled out, a plan for it is
refused with `Cause::Build`, and the example prints that finding and stops.

## CI, and what is not in it

CI compiles the examples with `-D warnings` on every push, and `cargo test` builds every example
whose features are on. Renaming an API that an example uses therefore breaks the build.

CI does not *run* the reading examples, because that needs a frame, and real frames are not in
the repository. `cargo test` does run the writing examples that build what they write
(`tests/write_examples.rs`), and runs `10` and `11` over a frame it builds. A reading example can
therefore compile and still be wrong when it meets a real file. Catching that is a
maintainer-local step:

```sh
ASTROFRAME_CORPUS=/path/to/corpus tools/run-examples.sh
```

The script builds the examples and the `astroframe` command, picks a spread of frames from the
corpus, and runs the command and every example that takes a frame over all of them. It runs each
of the others once, with its output in a temporary directory, and grades the exit status. With the
variable unset it skips and exits 0, as the `#[ignore]`d tests in `tests/corpus.rs` do, and for the
same reason no CI lane may set it.

The script checks for a clean exit and ignores the printed text. Pinning the output would mean
committing fixtures that encode real frame metadata, which the corpus rule exists to prevent. A
refusal is not a failure either, since a corpus of real files contains frames that are *supposed*
to be refused. The runner counts and prints those, fails on a panic or an abort, and fails an
example that never once succeeded.
