# Threat model — astroframe

## What this project does and where untrusted input enters

astroframe (crates.io `astroframe`) is a pure-Rust library that reads and writes FITS and XISF
astronomical image frames. Reading returns header metadata (geometry, exposure, pointing, keywords,
XISF properties) and pixels, as native samples or normalized to `f32` in `[0,1]`. Writing produces
FITS image HDUs or a monolithic XISF unit from native samples and a description, to a sink the
caller supplies. Callers are graders, ingest services, calibration pipelines, converters and
viewers fed frames from telescopes, public archives, collaborators, uploads and the web, and they
use the decoded numbers as scientific data. The crate sets `#![forbid(unsafe_code)]`
(`src/lib.rs`), has no C dependency and no build script in its default feature set, and writes
only to the sink or path its caller hands the writer.

**Every byte of the source is untrusted.** The calling program is trusted: the path it passes to
`Reader::open`, its `DecodeOptions` and the `Limits` in them, its destination slices, and its
`set_bounds` / `select_channel` arguments. Untrusted bytes enter only through a `Reader`
(`src/reader.rs`):

- **Construction**: `Reader::open(path)`, `Reader::seekable(R: Read + Seek)` (in-memory input is
  `Reader::seekable(Cursor::new(bytes))`), `Reader::sequential(R: Read)`, and the `DecodeOptions`
  finisher of each (`open` / `seekable` / `sequential`), which applies the caller's `Limits`.
  Construction sniffs `SIMPLE` / `XISF0100` and parses the first header unit: the FITS primary
  header, or the XISF preamble and the whole XML header, which includes decoding every `embedded`
  block's Base64/Base16 text and verifying its checksum. No attached pixel byte is read.
- **Walking**: `next_image()`. For FITS it parses extension headers and skips data units; non-image
  extensions and `IMAGE` extensions with `NAXIS = 0` are stepped over inside one call, and a
  tile-compressed `BINTABLE` is a declined position. For XISF it walks `<Image>` elements and the
  root-level `<Reference>`s that resolve to one. `current_header()` exposes geometry, bounds,
  scaling, `keywords()`, `properties()`, `cfa()`, `resolution()`, `display_function()`,
  `granularity()` and `decline_reason()`.
- **Pixels**: tier 2 is `read_image_into(&mut [f32])`, `read_samples_into(&mut Samples)` and the
  allocating `read_image()` / `read_samples()`. Tier 3 is `chunks()` → `Chunks::next_chunk()` and
  `for_each_chunk`, with `Chunk::normalize_into`; tier 2 is built on tier 3. `destination_len()`,
  `normalizer()`, `select_channel()` and `set_bounds()` shape the decode.
- **Property blocks** (XISF): `read_property_block(&PropertyBlock)` and
  `read_property_blocks(&mut [Property])` fetch the bytes of a block-valued property
  (`src/xisf/fetch.rs`) from an `attachment`, `inline:` or `embedded` location, verified,
  decompressed and unshuffled as a pixel block is, under `property_block_bytes` per block and
  `property_blocks_total_bytes` per reader. The module comment fixes the seven-step validation
  order, and no block buffer is allocated before step 7.
- **Sources** (`src/source.rs`): `Sequential` has no length, skips by read-and-discard bounded by
  `Limits::skipped_block_bytes`, and returns `Unsupported` for a block behind the cursor. `Seekable`
  measures the stream length at construction, which enables the geometry-versus-length check in the
  pixel phase, and skips by seeking. FITS never needs `Seek`. XISF attachment positions are offsets
  from the start of the unit (§10.3). Both sources begin where the `Reader` is built: every
  declared position and the measured length count from the caller's cursor, so a frame that is
  one member of a larger stream reads in its own coordinates (`docs/implementation-decisions.md`).

- **Writing** (`write`, `src/write/`, `src/spec.rs`): the program states a `Document` and
  `WriteOptions`, and is trusted for what it states. A converter copying untrusted frames builds
  that `Document` with `Document::push_header` or `from_header` from a header the reader reported,
  so attacker text (keyword and property values, comments, identifiers) and fetched property-block
  bytes reach `WriteOptions::plan` and the writer. The write design
  (`docs/design/2026-12-12-astroframe-write.md`) promises, as invariant W5, no panic, hang or file
  completed with invented bytes for any document, option, sample call or sink behaviour, and that
  no caller text changes the structure of the output. The seven write-side fuzz targets
  (`write_*`, `transcode`, `copy_lenient`) exercise it.

Feature gates, all on by default: `read` and `write` (the two directions' public items); `fits`
(hand-rolled, no dependency); `xisf` (`quick-xml`,
`lz4_flex` with `safe-decode` + `checked-decode`, `flate2` on `miniz_oxide`, `ruzstd`, `base64`);
`checksum` (`sha1`, `sha2`, `sha3`; inert without `xisf`). Off by default: `libzstd` (`zstd`,
binding the bundled libzstd, compiled from C), which supplies the zstd encoder of the writer and
nothing of the reader; this image builds with it. With no direction the crate compiles to the
shared types and the normalization primitive; with `read` and no format every reader constructor
returns `Unsupported`.

## What the crate promises on hostile input

`docs/design/2026-08-18-astroframe-library.md` is the specification the crate is graded against. A
finding is strongest when it falsifies one of these:

- **I5: no panic, no hang, no unbounded allocation for any input** (§ Invariants; § Errors,
  "Malformed input never panics … a contract, not an aspiration"; `src/lib.rs`). A panic found by
  the fuzzer is a release blocker (§ Hardening criteria, item 35). The contract covers *input*.
  Caller misuse returns `InvalidRequest` (item 31). The documented `# Panics` on a caller slice of
  the wrong length (`Normalizer::normalize_into`, `Chunk::normalize_into`) are programmer errors.
  The `unreachable!` / `expect` sites in `src/` guard internal invariants, so reaching any of them
  from input is a finding.
- **I4: no allocation from an unvalidated declared size** (§ Hardening: "Geometry is the ceiling;
  every other size the header declares is only ever a cross-check"). Buffers are sized from
  validated geometry bounded by the caps. A declared uncompressed size that disagrees with the
  geometry is `Malformed` before any allocation. Every compressed subblock inflates to exactly its
  declared length and then requires end of stream — XISF Revision 2's per-subblock *shall*
  (§10.6.1), on both subblock walks and including pairs owed no bytes after the last row; a pair
  whose two lengths differ is compressed, `c > u` included. The streaming walk checks the pairs a
  decode reads: a planar `select_channel` decode deliberately stops at the selected channel's last
  row and never opens the pairs after it (§ Hardening; `next_chunk` in `src/xisf/decoder.rs`), so
  a bad trailing pair there is `Ok` attached and `Malformed` embedded or checksummed. That is
  documented behaviour, not a finding. A pair whose lengths are equal is an
  uncompressed subblock and is copied from the stored bytes, never handed to a codec, so its
  length is exact by construction. The zstd window is checked before it is allocated. The XML header is read in 64 KiB chunks under its cap, never pre-sized.
- **Allocation proportional to input.** The fuzz oracle (`fuzz/src/lib.rs`, § Fuzzing) bounds
  *cumulative* allocation at `32 × input_len + 8 MiB` under tightened `Limits` (2¹⁸ samples, 1 MiB
  output). The rule behind it, from `docs/intentional-patterns.md`: **no per-occurrence allocation
  may be sized by a cap**. Anything allocated per image, per `<Reference>`, per subblock (an
  uncompressed one, and a failed `TryDecompress` attempt, included) or per extension must be sized
  by that occurrence's own bytes, not multiplied by a cap the input chooses freely. This class has
  been found and fixed many times (gigabytes from headers of about a megabyte), and it is the most
  productive place to look.
- **No silent repair** (§ The organizing principle). A frame that cannot be decoded under the
  documented rules is an error, never a best guess. Returning `Ok` with pixels that did not come
  from the bytes the header declares for that image violates this. **One documented, opt-in
  exception**: under `DecodeOptions::with_equal_length_subblocks(EqualLengthSubblocks::TryDecompress)`
  a subblock of equal lengths that the codec refuses is read as its stored bytes, so a damaged one
  decodes without an error unless a checksum is declared. That is the option working as specified,
  not a finding; the same fallback under the default `Uncompressed` reading (which never attempts
  the codec), on any pair whose lengths differ, or on a cap tripped during the attempt, is one.
- **Error classes and their order are specified** (§ Errors, § Errors → Validation order) and
  asserted by tests. **Decoded bits are public API** (§ Normalization).

## The caps

`Limits` (`src/limits.rs`) is a per-`Reader`, `Copy`, `#[non_exhaustive]` struct whose fields are
all public and settable by the caller. Tripping a cap is `LimitExceeded`. § The caps is the single
normative home of the caps.

| Field | Default | What it bounds |
| --- | --- | --- |
| `xml_header_bytes` | 8 MiB | Declared XISF header length, refused before the read. Also the real bound on `embedded` pixels (about 6 MB decoded) |
| `xml_depth`, `xml_elements` | 64, 100 000 | Parser nesting depth; elements (nodes) allocated |
| `attributes_per_element`, `attribute_value_bytes` | 4096, 1 MiB | Attributes parsed per element; one attribute's text |
| `subblock_count` | 4096 | Entries in one `subblocks` attribute. Their sums are also checked against the stored and geometry-implied sizes |
| `keyword_value_bytes` | 1 MiB | One assembled `CONTINUE` value, checked as it grows (FITS cards and XISF `FITSKeyword`s) |
| `stored_block_multiple`, `stored_block_floor_bytes` | 2×, 1 MiB | A declared `attachment:pos:size`, the one declared size that becomes an allocation, for every block held whole rather than streamed |
| `zstd_window_bytes` | 8 MiB | The window a zstd frame header declares |
| `property_block_bytes` | 64 MiB | One property block's stored size and its decoded size, each, refused before allocation. The whole bound of a `String` block |
| `property_blocks_total_bytes` | 256 MiB | Every property-block fetch one reader admits, each charged when admitted and kept charged if it then fails |
| `fits_header_bytes`, `fits_header_cards` | 8 MiB, 4096 | 2880-byte blocks read while looking for `END`; cards stored |
| `hdus_per_advance` | 4096 | HDUs stepped over inside one `next_image()` |
| `total_samples` | 2³⁰ | The **file's** `w × h × c`, checked first in the pixel phase, before any buffer, regardless of `select_channel` |
| `decoded_output_bytes` | 2³⁰ | Bytes written to a tier-2 destination. Narrowed by `select_channel`; tier 3 is exempt |
| `materialized_bytes` | 2³⁰ | Each buffer the crate allocates for itself, at that buffer's own size: whole-image scratch, stored block, staging row, a subblock held whole (LZ4, or attempted under `TryDecompress`) |
| `skipped_block_bytes` | 2³⁰ | One read-and-discard on a sequential source. Not consulted where skipping is a seek |
| `images_per_source` | 256 | `next_image()` advances. Occurrences past it are not built |

Size arithmetic is checked `u64`, narrowed once at the allocation site through `limits::narrow` (a
value that does not fit `usize` is `LimitExceeded`). The caps are not cumulative:
`materialized_bytes` applies per buffer, so a `Rows`-granularity decode of an image larger than the
cap is allowed. Caps also multiply, and the design records the joint header-only ceiling as about
1.05 GB from about 2.2 MB of input (§ The caps, "What the caps bound jointly"; § Fuzzing).

## XISF data-block locations: the crate opens nothing the input names

`parse_location` (`src/xisf/block.rs`) recognizes `attachment:<pos>:<size>` (and `attached:`),
`embedded`, `inline:<encoding>` and `url(…)` / `path(…)`. Only the first two are ever read:

- `attachment` is read from the same source at the declared offset. It is declined `Malformed` in
  the header phase if it lies inside the header region (`refuse_attachments_inside_the_header`,
  `src/xisf/decoder.rs`), and checked against the source length and the stored-block cap in the
  pixel phase.
- `embedded` is Base64 or lowercase hex text in the child `<Data>`, decoded during the header parse.
  Its `compression` and `subblocks` are read from `<Data>` (§10.6).
- `inline:` on an `<Image>` is declined `Malformed` (§11.5).
- `url(…)` / `path(…)` on an `<Image>` is declined `Malformed`, since §10.2 forbids external blocks
  in a monolithic unit, and `materialize` returns `Malformed` if one ever reaches it.
- On a `<Property>`, an `attachment`, `inline:` or `embedded` block is read only when the caller
  asks for it (`read_property_block`). `url(…)` / `path(…)` yields
  `PropertyValue::Unavailable(PropertyUnavailable::External)`: nothing is fetched or opened, and
  the address is not reported. Thumbnail, `ICCProfile` and `Table` blocks are never read.

The only filesystem access in `src/` is on paths the caller passes: `File::open` in
`Reader::open` and `DecodeOptions::open`, and `File::create` in `WritePlan::create`. There is no
network code. Distributed XISF is out of scope precisely because `url` and `path` would mean
fetches and filesystem traversal driven by the attacker (design doc, § Deferred and out of scope,
item 2). **Any path by which the crate opens, stats or fetches a file,
path or URL named inside an input is Critical.**

## Checksums (`checksum` feature)

The API has no "verified" flag: a successful read is the verification. A block declaring
`checksum="alg:digest"` is hashed over its *stored* (compressed) bytes, and the digest must match
before anything decompresses, unshuffles or delivers it (§ Decisions the implementer must not
silently change, "Checksum before decompression, always"; XISF §10.6.2). A mismatch is
`ChecksumMismatch`: at construction for an `embedded` block, at the first pixel call for an
attachment. A checksummed block is never streamed (`is_streamable`), so no chunk precedes
verification. With the feature **off**, `codec::verify` returns `Unsupported` and the position
declines, so nothing unverified is delivered; `tests/checksum_feature_off.rs` covers this and runs
only under `--no-default-features --features read,write,fits,xisf`. The checksum is read from the
element that serializes the block, the `<Image>` (§10.5); for `embedded` only `compression` and
`subblocks` move to `<Data>`. A property block follows the same rule when it is fetched: its
digest is computed over the stored bytes before decompression, and a checksum this build cannot
verify is `Unsupported` before anything is read. Blocks the crate never reads (thumbnails, ICC
profiles, tables) are not verified, which §10.5's on-demand rule permits. FITS `CHECKSUM` /
`DATASUM` are reported and deliberately not verified.

A file's author controls its digests, but verification still matters. A signed XISF unit seals its
attachments through checksums carried in the signed header (§9.5, §10.5), and a consumer that
verifies the XML signature by other means relies on this crate to enforce the block digests.
Delivering a sample from a block whose declared digest was not computed, or did not match, breaks
that seal.

## Components that matter most / least

Most important, in this order:

1. `src/xisf/`. `xml.rs` is a guarded pull parse into an arena (DOCTYPE refused; only character
   references and the five predefined entities resolve). `image.rs` and `keywords.rs` hold the
   per-occurrence metadata, `<Reference>` resolution and `CONTINUE` assembly across references,
   which is where the cap-multiplication family lives. `block.rs` and `codec.rs` cover location,
   compression and subblock parsing, decompression, unshuffle, verification and the streaming
   `BlockReader`. `decoder.rs` holds the pixel phase, the stored-block cap and the offset
   arithmetic. `fetch.rs` is the property-block fetch and its total charge.
2. `src/fits/`: `cards.rs` (card grammar, character set, `CONTINUE` / `HIERARCH` folding), `hdu.rs`
   (sizing keywords, the data-unit size formula, `INHERIT`), `decoder.rs` (HDU walk, skip, rows).
3. The writer, for what a hostile frame reaches through a converter. `src/spec.rs` (`Document`,
   `push_header`, `from_header`); `src/write/plan.rs` (validation, findings, every size and
   position); `src/write/writer.rs` (the sink, the header reservation, position checks);
   `src/fits/encode.rs` (card rendering, quoting, `CONTINUE` and `HIERARCH`);
   `src/xisf/encode.rs` and `src/xisf/compress.rs` (the XML emitter and escaper, block layout,
   shuffle, the encoders and the raw fallback); `src/write/convert.rs` and
   `src/write/sample_convert.rs` (the built-in converters).
4. `src/reader.rs` (phase machine, cap ordering, chunk ranges), `src/source.rs` (skip, seek and
   position bookkeeping), `src/samples.rs`, `src/header.rs`, `src/metadata.rs`.
5. `src/normalize.rs`, a pure function of numbers the caller can see: bugs there are correctness,
   not memory safety.

Worth probing:

- Arithmetic that adds a declared offset or length to a product of the geometry: XISF `position`
  plus a row offset, subblock cursors, FITS `data_start`.
- Every loop whose length is bounded by a cap (`images_per_source`, `subblock_count`,
  `xml_elements`, `hdus_per_advance`, N references to one node).
- Subblocked blocks, which two code paths walk over the same list: streaming and materializing.
- Chunk `range()` against `destination_len()`. A caller indexing `buffer[chunk.range()]` in the
  documented idiom must never be made to panic.
- How declared positions are resolved for each source shape: sequential, seekable, and either one
  whose cursor is not at offset 0 when the `Reader` is built (`tests/pipeline.rs` pins the
  agreement for both formats).
- `select_channel` against the caps and staging buffers; re-reading an image on a seekable source;
  the rule that an error poisons the rest of that image (`pixels_failed`).
- Property blocks reached through many `<Reference>`s, fetched one by one and as a list, against
  `property_blocks_total_bytes`; attachments out of order on a sequential source.
- A transcode of a hostile frame: any text the reader admitted reaching the FITS card renderer
  and the XML escaper under both `Conformance` values, and the plan's upper bounds against what
  the writer then emits.

- `ffi/`, the C interface, is the one place this repository uses `unsafe`. Memory unsafety or a
  panic that crosses the boundary is in scope when the caller keeps the rules at the top of
  `ffi/src/lib.rs`; breaking those rules is the caller's defect.

Lower priority: the empty and partial feature sets, and 32-bit `usize` narrowing (CI runs `i686`;
the target may not be installed here, so reason about it from `limits::narrow`).

Out of scope: `tools/`, `reference/` (a gitignored specification copy), `.github/`, the
`examples/` drivers, the harness code in `tests/` and `fuzz/`, and dev-dependencies such as
`fitsrs`. Bugs inside `quick-xml`, `lz4_flex`, `flate2` / `miniz_oxide`, `ruzstd`, `base64`, the
RustCrypto hashes or libzstd (through `zstd`) are in scope only when astroframe hands the dependency
input it was supposed to bound first (a window, an output length, a header) or misuses its API.

## The command

`astroframe convert FRAME... --to fits|xisf [options]` is a command users install. Its crate is
`cli/`, a workspace of its own (`cargo run --release --manifest-path cli/Cargo.toml -- convert ...`),
and `cli/src/convert.rs` is the pipeline a downstream converter runs: `Reader::open`,
`push_header` for every position, every property block fetched, `plan`, a temporary file
beside the output, a second reader streaming chunks to `write_at`, `finish`, sync and rename. It
is in scope as the end-to-end route by which a hostile frame becomes a file someone else trusts,
and a reproducer that drives it is welcome alongside the library-level test.

What it promises, from its module comment:

- The output path comes from the command line and the input's file name only, never from the
  frame's content. It is never an input of the run, never an output this run already wrote, and
  never an existing file unless `--force`. The temporary file is opened with `create_new` and
  removed on any failure after it exists.
- With `--strict`, any loss skips the input: nothing is written when a finding is `NotWritten`,
  `Altered`, or converts samples.
- A frame whose second read does not match the header pass (a declined or extra position) is an
  error, never a file written from a plan made for different bytes.
- Values from the frame are not reported, except that the reason an input is skipped or a property
  not carried can quote what is wrong. Findings name keywords and properties, and those names come
  from the frame. Control characters in either are escaped (`cli/src/text.rs`).

`astroframe info FRAME... [--metadata] [--json]` (`cli/src/info.rs`) walks the headers and decodes
no pixel. It prints values from the frame under `--metadata` alone, so without it a value reaching
either stream, a quotation in a decline reason included, is Low. Control characters are escaped in
its JSON too, and the JSON is one well-formed document whatever the frames hold.

How to rate it: the library's defects found through the command keep the library's rating, for
example an output whose reread differs from the source with no finding naming the difference
(Low, W3), or a structure change in the output (High). For the command's own code: an output or
temporary path derived from frame content, or any file opened that the command line did not
name, is Critical. Writing over an input of the run, or over an existing file without `--force`, a
partial file left at the output name, or a lossy file written under `--strict`, is Medium. Frame text reaching
the terminal unescaped (control characters or escape sequences in a keyword or property name) is
Low. Command-line parsing on the operator's own arguments is not a finding.

## How to exercise it

The checkout is at `/src`. The image is offline (`CARGO_NET_OFFLINE=true`) with every dependency of
the root crate, of `fuzz/` and of `cli/` (workspaces of their own) fetched. Already built: `cargo test --locked
--features libzstd --all-targets --no-run` and `cargo test --locked --no-default-features --features
read,write,fits,xisf --no-run`. `cargo +nightly fuzz build` (AddressSanitizer) is attempted too; nightly
drift can make it fail, and that failure is not a finding.

- **Tests.** `cargo test --locked --features libzstd` runs the suite, every feature on, and `cargo test --locked
  --no-default-features --features read,write,fits,xisf` runs the checksum-off configuration. For one file:
  `cargo test --locked --features libzstd --test <name> -- <filter>` (`ls tests/`).
  `tests/COVERAGE.md` maps each invariant to its tests.
- **Overflow.** The test profile has `opt-level = 2` with overflow checks on, so an arithmetic
  overflow panics under `cargo test`. Rerun with `--release` to describe release behaviour
  (wraparound).
- **Fuzzing.** `cargo +nightly fuzz list`, then `cargo +nightly fuzz run <target> --
  -max_total_time=600`. Fourteen targets: seven read the input as a file (`decode_*`,
  `*_header`, `xisf_block`, `xisf_property_blocks`), and seven write (`write_*` take a
  description, `transcode` and `copy_lenient` read the input as a file, then plan, write and
  reread it). Every target uses tightened `Limits` and panics when cumulative allocation exceeds
  its bound in `fuzz/src/input.rs`, so an oracle trip shows up as a crash: the read half
  `ALLOC_MULTIPLE` (32) × input length + header cap, plus a property-block allowance where blocks
  are fetched, and the write half `WRITE_MULTIPLE` (16) × the plan's predicted output + header
  cap. The seeds in `fuzz/corpus/` are synthetic, and `tests/fuzz_replay.rs` replays them on
  stable. The libzstd encoder is not fuzzed: the fuzz crate does not enable `libzstd`.
- **No real-file corpus is available.** `ASTROFRAME_CORPUS` is unset and must stay unset, and the
  `#[ignore]`d corpus tests skip. Build inputs byte by byte, as the tests do, with the helpers in
  `tests/common/` (add `mod common;`). FITS: `Hdu`, `file`, `card`, `raw_card`. XISF: `xisf::Unit`,
  `attached_image`, `embedded_u16`, `raw_unit`, `zlib`, `lz4`, `zstd_raw`, `shuffle`,
  `checksum_attr`, `base64`, `hex`. Sources: `CountingRead`, `FailingRead`. Sinks that fail at a
  chosen byte are in `tests/common/sinks.rs`, and reread comparisons in `roundtrip.rs`. Allocation:
  `alloc::{reset, total, peak}`, a counting global allocator. Its counter covers the whole process,
  so take each measurement inside one `#[test]` or run with `--test-threads=1`.
- **Sandbox.** 2 CPUs and 8 GB RAM. The default caps admit 1 GiB destinations, so lower the
  `Limits` in a reproducer when the claim is about proportion rather than absolute size.

## How you rate severity

A finding counts when a program that uses only the public API, with `Limits::default()` or a
tightened `Limits`, can be made to misbehave by bytes the attacker controls. Name the feature set.
On the write side the attacker controls the frame a converter reads and copies into a
`Document`; the program's own description, options and samples are trusted, but the writer still
promises not to panic on any of them (W5).

- **Critical**: memory unsafety reachable from input (impossible in-crate under
  `forbid(unsafe_code)`, so it would mean a dependency fed out-of-contract input); the crate
  opening, stat-ing or fetching a file, path or URL named by the input; the writer writing to
  anything but the sink or path its caller handed it.
- **High**: pixels or metadata delivered from bytes outside the part of the source the caller
  handed over. A documented cap bypassed so a small input drives memory or CPU far past what the cap
  names, or an abort (OOM, stack overflow), including allocation far above the fuzz oracle along a
  multiplier the input chooses. Non-termination, or a hang on a sequential source. Any sample
  delivered from a block whose declared checksum was not computed or did not match; decompression
  before verification; a checksummed block delivered with `checksum` off. Text from a document
  built by `push_header` or `from_header` over an untrusted frame changing the structure of the
  written output under either `Conformance` value: adding or ending a FITS card or HDU, or an
  XML element or attribute (write design, § Hardening → No caller text changes the structure of
  the output).
- **Medium**: a panic reachable from a public entry point on crafted input (it can be caught, but
  the contract says there are none, and the maintainer treats any panic as a release blocker). `Ok`
  returned with pixels that do not come from the bytes declared for that image: header bytes,
  zero-fill, a truncated block padded out, a stale buffer. Resource use above a cap or the oracle by
  a bounded factor. A decline bypassed so a declined feature decodes. In the writer, a panic or
  hang from any document, option, sample call or sink behaviour, or a file completed with
  invented bytes (W5); write-half allocation above the oracle.
- **Low**: wrong decoded samples on valid input, a wrong error class, a validation-order
  divergence, or a cap tripping on a valid input it should admit. In the writer, a violation of
  W1 to W4 on valid input: a reread that differs from what was supplied with no finding naming
  it, or a plan whose verdict or findings disagree with the write. Report these too: the decoded
  bits, the error classes, what a reread reports and a plan's verdict are public API.

Under raised `Limits` (up to `u64::MAX`, which the repository's own tests use), resource use within
what the raised caps name is not a finding. A panic or arithmetic overflow under raised caps is
still rated as above, because the crate explicitly guards geometry products against it
(`check_total_samples`, `src/reader.rs`).

## Reports and patches

`report_guidelines.md` and `patch_guidelines.md`, beside this file, say how reports and patches
should look.

## Anything to leave alone

- **Documented declines are not bugs**: tile-compressed FITS (`ZIMAGE = T`), random groups,
  `NAXIS = 1` or `> 3`, zero-length axes, `Complex32/64`, `CIELab`, external and `inline` image
  locations, unknown codecs and checksum algorithms, FITS float or non-unsigned-convention scaling
  for *normalized* output, XISF signature verification, and properties whose block is external or
  unreadably declared (`PropertyValue::Unavailable`). Every row of the design doc's
  § Deliberate divergences from prior art is intended too, for example decoding `Gray` with two
  channels or accepting `attached:`.
- **Allocation up to the caps from a small declaration is by design.** On a sequential source, a
  header of about a hundred bytes can drive the allocating `read_image()` / `read_samples()` up to
  `decoded_output_bytes` before the short read is discovered (§ Hardening).
- **The joint header-only ceiling is accepted.** About 1.05 GB from about 2.2 MB, reached by 256
  images that each compose a distinct `CONTINUE` chain through `<Reference>`, is pinned in
  `tests/header_alloc.rs`, and a fuzz run that reports it is triaged against § Fuzzing as accepted.
  The same figure reached by assembling *one* shared value repeatedly is a defect.
- **Caps that look like gaps but are not**: `skipped_block_bytes` is not consulted on seekable
  sources, `decoded_output_bytes` does not govern tier 3, `materialized_bytes` applies per buffer,
  and `total_samples` counts the file's channels even under `select_channel`. A borrowed
  destination's contents are unspecified after an error.
- **`src/normalize.rs` is deliberate.** It computes `((x − lo) as f32) × k` with
  `k = 1 / ((hi − lo) as f32)`, with no `mul_add`, a hand-written NaN-preserving clamp and a `-0.0`
  fix-up. `docs/intentional-patterns.md` explains each choice; do not simplify it.
- **Deliberate non-issues**: the digest comparison is not constant-time (digests are not secrets);
  SHA-1's weakness is the specification's choice; FITS `CHECKSUM` / `DATASUM` are not verified;
  `BLANK`, `PEDESTAL`, XISF `offset`, `ROWORDER` and `orientation` are reported and never applied.
- **The write side's accepted costs.** The writer never emits `Reference` and writes document
  keywords under every XISF image, so a transcode of a small hostile frame can need far more
  header text than it read (about 84 MB from 1.8 MB of FITS, 256 MiB from 2.2 MB of XISF). That
  is accepted and reported before the write, in `WritePlan::residency` and the `ReaderLimits`
  note (write design, § Hardening → What a hostile source can make the writer hold). Output that
  the caller's data carries past a reader's default `Limits` is a `Note`, not a refusal; of those
  excesses, only an XISF header past 2³² − 1 bytes is refused.
- **Written bytes are not the contract.** What a file rereads to and what the plan says are;
  element order, encoder output and what a default level or `Subblocks::Auto` resolves to may
  change. A `Lenient` write of a `NonConforming` item, and a `Strict` refusal, are the option
  working. Attached converters and observers are caller code, outside W5: a panic in one poisons
  the writer by design.
- **Performance is out of scope.** Throughput and peak-memory ratios above the design's targets are
  not findings unless growth is unbounded.
