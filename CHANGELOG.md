# Changelog

Every published version is recorded here, newest first. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

## How this crate versions

**The library, the C interface in `ffi/` and the `astroframe` command in `cli/` have one version**,
from 0.5.1 on, and are released together. A version that breaks one of them is a breaking version of
all three, and its entry says which one broke.

**The decoded bits are part of the public API.** A release that changes one ULP of output for
an input a previous release decoded is a breaking change, which below `1.0` means `0.1 → 0.2`
and never `0.1.0 → 0.1.1`. Whether a change moves a bit is a judgement about arithmetic rather
than a property of a commit-message prefix, so the exhaustive tests in `tests/normalization.rs`
and a cross-revision comparison over the corpus are what settle it. **Every entry below states
whether decoded output moved, and what was compared to establish it.**

A *decline* is not a decode: a position the crate refuses with a stated reason has no decoded
output to move. Entries that change what is declined say so, because that is visible to a
caller even though no sample changes.

For written output the contract is what a file decodes to and what the plan says, never the
bytes. A release that changes the bytes written for a document while every reread is unchanged
is not breaking: an encoder upgrade, what a default level or `Subblocks::Auto` resolves to,
element order, and the version in `XISF:CreatorModule`, which is why every release changes
written bytes. A release that changes what a reread reports for some document and options (a
sample bit, a keyword or property tuple, an attribute, the output of a built-in converter
included) is breaking, and so is one that changes a plan's verdict: what is refused, a
finding's `Effect` or `Cause`, a finding added or removed (a `Note` included), the order of the
findings, the class of a refusal, or a name a `Subject` carries. `Finding::detail`, a `Display`
form, an error's text, a variant added to a `#[non_exhaustive]` enum and a `Residency::bytes`
figure are not part of it. `tests/write_matrix.rs` and `tests/write_validation.rs` are what
settle it, so **every entry from 0.5.0 on also states whether a reread of written output moved
and whether a plan's verdict moved.**

## [Unreleased]

- The example `convert` is the `astroframe` command's `convert`, which installs without Rust. It is a
  crate of its own, `astroframe-cli`, so the package of this library no longer holds the example.
- `quick-xml` 0.43, in the library, the C interface and the command. **This changes what is accepted**:
  an XISF header is `Malformed` when it holds a character reference to U+FFFE or U+FFFF, which XML
  does not allow, or an element with an attribute that has no name before its `=`. With
  `attribute_value_bytes` raised above 10,000,000, so is a value longer than that which holds
  `&lt;`, `&gt;`, `&quot;` or `&apos;`. For the command, a change to which inputs are refused is
  breaking.

**Decoded output** was compared over the 75 XISF units among the fuzz seeds and 2,000,000 mutated XISF
headers, each read with `quick-xml` 0.42 and 0.43. Where both decode, headers and samples are equal.
`tests/corpus_digests.rs`, run over the corpus with each, writes the same file: no sample moves, and
no frame of it is refused that was read before.

**No reread of written output moves and no plan's verdict moves.** No writing code changed, and
`tests/write_matrix.rs` and `tests/write_validation.rs` pass as they stood at 0.5.1.

## [0.5.1] — 2026-12-18

- `Reader::read_samples_into_slice` decodes native samples into a `&mut [T]` the caller owns,
  such as part of a larger allocation. `read_samples_into` is a dispatch onto it.
- The example `10_streamed_copy` refuses an output file that exists. Given its input as the
  output, it truncated the frame it was reading.
- `ffi/` holds `astroframe-ffi`, an unstable C and C++ interface with a version of its own. It is
  not part of this crate's package.

**Decoded output does not move.** `tests/corpus_digests.rs`, run over the corpus at 0.5.0 and at
this revision, wrote 5,910 lines each for 1,566 files, and the diff of the two is empty. The one
change to decoding is the copy of decoded samples into a caller's buffer, which that test takes.

**No reread of written output moves and no plan's verdict moves.** No writing code changed, and
`tests/write_matrix.rs` and `tests/write_validation.rs` pass as they stood at 0.5.0.

## [0.5.0] — 2026-12-14

The release that ships the writer: FITS image HDUs and monolithic XISF units from native
samples and a description of each image, to any `std::io::Write` sink, with a plan that says
before the first byte what a reread would lose. Reading and writing sit behind the `read` and
`write` features, both on by default.

**Decoded output does not move.** No sample, no normalized value, no error class and no
granularity changed for any input 0.4.1 decoded. The write work moved code the reader calls (the
value lexers and the keyword packing to `src/keyword_text.rs`, the XISF spellings to
`src/xisf/wire.rs`, step 1 of the normalization to a crate-private function, the Base64 and
Base16 decoders to in-place forms), so the claim rests on three comparisons against 0.4.1,
each made under 0.4.1 and under this release:

- **The test suite, per direction.** Every test file of 0.4.1 is in this release's suite.
  `tests/normalization.rs`, the exhaustive normalization tests, and `tests/deprecations.rs` are
  byte for byte those of 0.4.1. The others gain a feature gate and tests, and some move a helper
  to `tests/common/`; one assertion changes, the block-valued property of
  `tests/xisf_decisions.rs`, listed under Breaking.
  The suite passes under the default set, under `read,write,fits,xisf` (no `checksum`), under
  `write,fits,xisf,checksum` (no `read`), under `read,write` (no format, by name, with
  `tests/normalization.rs` among the files), and under `--features libzstd`; 0.4.1's suite
  passes under 0.4.1.
- **The corpus digests.** `tests/corpus_digests.rs`, run over the corpus at 0.4.1 and at this
  release, wrote 5,910 lines each: 1,566 files, 2,958 positions across the two
  `EqualLengthSubblocks` readings of every XISF file, 2,822 of them decoded, 120 declined and 16
  above the sweep's pixel budget. The diff of the two listings is empty: 0 sample digests, 0
  normalized digests, 0 error classes and 0 granularities changed.
- **The reported keyword and property tuples.** A listing of every keyword and property tuple
  each corpus position reports, one digest per tuple, made the same way at both revisions:
  76,462 tuples, 59,196 keywords and 17,266 properties. They differ in exactly the two rules the
  corpus exercises and nowhere else: 2,396 XISF `COMMENT` and `HISTORY` keywords with an empty
  value, in 1,108 files, and the 2,052 block-valued properties, in 419 files. The 676 FITS
  records named `COMMENT`, `HISTORY` or blank report what they reported in 0.4.1, since none in
  the corpus holds text 0.4.1 read as a value, and no XISF keyword in the corpus has an empty
  name. The other 56,124 keywords and 15,214 text-valued properties are identical.

**Reported metadata moves, in four ways, each listed under Breaking with what 0.4.1 reported:**
the reading API behind `read`; a FITS record named `COMMENT`, `HISTORY` or blank is commentary
whatever follows the name; an XISF `COMMENT` or `HISTORY` keyword with an empty value, and an
XISF keyword with an empty name and an empty value, are commentary; and a block-valued XISF
property is reported as its description, with `Reader::read_property_block` and
`Reader::read_property_blocks` to fetch its bytes. That makes this a minor bump at `0.x`.
Nothing is deprecated and no path moves.

**Written output is new in this release,** so nothing written can move against an earlier one.
Its contract is the one stated above: what a file decodes to and what the plan says.

**The steps, each with its own comparison.** The reader's files are regrouped behind a feature
and no arithmetic, cap, error class or validation order changed: step 1 of the normalization is
one crate-private function with the body it had, and the FITS value lexers, the keyword packing
and the text-level `HIERARCH` fold moved to `src/keyword_text.rs` with their bodies unchanged.
Compared: the 0.4.1 suite, unchanged in what it asserts, under the default set, under
`read,write,fits,xisf`, and under `read,fits,xisf,checksum`, the exhaustive
`tests/normalization.rs` included, which also runs with no feature at all.

**Reported keywords move for three shapes of commentary,** listed under Breaking. No sample, no
geometry, no decline and no error class moves with them, except that a FITS header whose
`COMMENT`, `HISTORY` or blank-named record held `= ` followed by text no value parser accepts
was `Malformed` and is read. `tests/commentary.rs` holds one hand-built fixture per rule.

**Reported properties move for block-valued XISF properties,** listed under Breaking: a
`<Property>` whose value is a data block was `PropertyValue::Unavailable` and is
`PropertyValue::Block` or `PropertyValue::Unavailable(reason)`. That is a breaking change to
reported metadata. The header phase reads no byte of a property block and parses none of its
stored-form attributes, so no sample, no geometry, no decline and no error class moves with it:
the pixel path's `byteOrder` grammar is the function the property path calls, with its body
unchanged. Compared: the suite before and after the change, `tests/normalization.rs` included,
under `--all-features`, and the 32-combination feature powerset. `tests/property_blocks.rs`
holds the hand-built fixtures.

**The bytes of a block-valued property held in the header can be fetched,** listed under Added.
The fetch shares the Base64 and Base16 decoders with the pixel path's `embedded` blocks, and
those decoders read the text in place instead of from a copy with its white space removed. That
changes which allocation holds the decoded bytes and nothing else: no decoded byte, no refusal
and no error class moves. Compared: unit tests holding the in-place decoders to the
stripped-copy decode they replace, byte for byte and refusal for refusal, over every length
across three of the Base64 decoder's chunk boundaries, white space at five strides, every
one-character change and deletion at the text's ends and chunk boundaries, and every Base16
text of up to four characters over digits, refusals and white space; and the suite before and
after the change, `tests/normalization.rs` included, under `--all-features` and under
`read,write,fits,xisf`. The two property-block caps are new fields of `Limits` and govern
nothing but the fetch.

**The bytes of an attached property block can be fetched, and a list of them in one call,**
listed under Added. The fetch reads an attachment through the cursor the pixel blocks use, so on
a sequential source the order of pixel reads and fetches is the caller's, and a pixel block a
fetch has passed is `Unsupported` as any block behind the cursor is. The pixel path itself reads
as it did: the sequential source's check of a target position (behind the cursor, or further
ahead than `skipped_block_bytes`) is one function that `seek_to` and the fetch both call, with
the refusals, their classes and their messages unchanged. Compared: the suite before and after
the change, `tests/normalization.rs` included, under `--all-features` and under
`read,write,fits,xisf`.

**Across the property-block work, no decoded sample moves.** It moves reported metadata only.
The exhaustive `tests/normalization.rs` is unchanged and passes, and the corpus comparison is
unchanged: `tests/corpus_digests.rs`, run over the corpus at 0.4.1 and at the head of each
property-block step, wrote 5,910 lines each, and every diff against 0.4.1 is empty. The
documented `--ignored` corpus sweep passed, its XISF-against-FITS and `fitsrs` differentials
included.

### Breaking

- **A block-valued XISF property reports its description.** `PropertyValue::Unavailable` was a
  unit variant for every `<Property>` with a `location` and no `value`. It carries a
  `PropertyUnavailable` reason, and it is reported only for a block this crate does not read:
  `External` for a `url(…)` or `path(…)` location, `InvalidDeclared` for a declaration that
  cannot be read (a `location` that is not a §10.3 form, an inline encoding other than `base64`
  or `hex`, `embedded` with no `Data` child or no readable `encoding`, a `byteOrder` other than
  `little` or `big`, a vector type without a readable `length`, a matrix type without readable
  `rows` and `columns`). Every other block-valued property is `PropertyValue::Block`, a
  `PropertyBlock` reporting its `dimensions()`, `byte_order()` and attachment `position()`. A
  match on `PropertyValue::Unavailable` no longer compiles and becomes
  `PropertyValue::Unavailable(_)`, and `as_str()` answers `None` as before for both.
- **A FITS record named `COMMENT`, `HISTORY` or blank is commentary whatever follows the name**
  (FITS 4.0 §4.4.2.4). `COMMENT = 'x' / y` was a keyword with the value `x` and the comment `y`.
  It is `ValueKind::Commentary` with an empty value and the text `= 'x' / y`: bytes 9 to 80,
  trimmed at the end.
- **An XISF `COMMENT` or `HISTORY` keyword with an empty value is `ValueKind::Commentary`,** and
  so is a keyword with an empty `name` and an empty value. Each was `ValueKind::Other`. The
  value stays empty and the text stays in `comment`, the empty text when the element has no
  such attribute. An empty value is a `value` attribute that is absent, empty or ASCII blanks
  only. `value="''"` is the null string and stays a valued keyword.
- **The reading API sits behind a `read` feature, on by default.** `Reader`, `Chunk`, `Chunks`,
  `DecodeOptions`, `EqualLengthSubblocks`, `Source`, `Sequential`, `Seekable` and `Image` exist
  under it; in 0.4.1 they existed in every build. A build with
  `default-features = false, features = ["fits"]` has no `Reader` until it adds `"read"`: a
  compile error naming `Reader`, fixed by one word. `fits` and `xisf` gate no public item, as
  before, and a file in a format the build lacks is `Unsupported`.

### Changed

- The crate metadata names a reader and a writer: the description is "Pure-Rust reader and
  writer for FITS and XISF astronomical image frames", `codec` replaces `decoder` among the
  keywords, and `multimedia::images` joins the categories.
- **A `write` feature exists, on by default.** It enables `lz4_flex`'s `safe-encode` when `xisf`
  has brought that crate in, and gates the description of an output listed under Added.
- **The examples live in `examples/read/`** under the names they had, each declared in
  `Cargo.toml`. `cargo run --example 01_header` is unchanged.
- CI and the local commands build the default set rather than every feature, so no lane but
  the `libzstd` one compiles C; that lane checks the feature adds exactly the twelve packages
  under `zstd`. docs.rs builds the default set, which documents every public item.

### Added

- `PropertyValue::Block`, `PropertyValue::Bytes`, `PropertyValue::as_block` and
  `PropertyValue::as_bytes`, and the types `PropertyBlock`, `BlockBytes`, `BlockDimensions`,
  `ByteOrder` and `PropertyUnavailable`, in every configuration. A header never holds `Bytes`.
- `PropertyType::as_str`, the §8.4.4 name of a property type, in every configuration: the
  primary name for a type the specification defines, whichever spelling the file used, and the
  carried text for `PropertyType::Other`.
- `Reader::read_property_block`, under `read`: the bytes of a block-valued property one of the
  reader's headers reported, as `BlockBytes`. They are the uncompressed block of XISF §10.4,
  verified, decompressed and unshuffled as the file declares, with no byte swapped and no
  number decoded. A block held in the header (`inline` or `embedded`) fetches from any source at
  any time. An attached block is read at its `position()`: a seekable source reaches it at any
  time, and a sequential one reaches it ahead of the cursor by read-and-discard, under
  `skipped_block_bytes`, and refuses it behind the cursor as `Unsupported`. A description from
  another reader is `InvalidRequest`. The fetch validates in a fixed order: the request, the
  stored-form attributes, the sizes, the per-block cap, the source, the total, then the bytes.
- `Reader::read_property_blocks`, under `read`: every `Block` value of a list the caller owns
  replaced by the `Bytes` `read_property_block` returns for it, every other value and field left
  as it was. Blocks held in the header are fetched first, in list order, then attachments in
  ascending `position()`, so a sequential source serves a list whose attachments are out of
  order. Values sharing one description are fetched once, one read and one charge. The first
  failing fetch ends the call with that fetch's error, the values before it replaced.
- `Limits::property_block_bytes` (64 MiB) and `Limits::property_blocks_total_bytes` (256 MiB),
  with `with_property_block_bytes` and `with_property_blocks_total_bytes`. The first bounds one
  block's stored and decoded sizes, each; the second bounds the sum of every fetch a reader
  admits, each charged the larger of its two sizes when it is admitted, whether or not it then
  succeeds. Neither image cap governs a property block.
- `ImageSpec`, `Document` and `FeedOrder`, under `write`: the description of an output. An
  `ImageSpec` states one image's geometry and sample format, fixed when it is built and checked
  then (a zero axis, a sample count beyond `usize` and a byte count beyond `u64` are each
  `InvalidRequest`), its FITS scaling, the order its samples arrive in, eleven optional
  attributes and its own keywords and properties. A `Document` holds the images in order and the
  keywords and properties that belong to the file. `ImageSpec::from_header`,
  `Document::from_header` and `Document::push_header` build either from a header the reader
  reported, the image at image scope only and the document's lists at document scope, without
  copying a list. Building a description reads and decodes nothing, so no decoded output moves:
  no function the reader calls changed, and the suite under `--all-features` and under
  `read,fits,xisf,checksum` passes as it did.
- `WriteOptions`, `WritePlan`, `WriteReport`, `ImageReport` and `Finding`, under `write`: the
  options of a write and the plan made from them before anything is written. `WriteOptions`
  has fifteen flat fields, one `with_` setter each, and the enums they take (`Conformance`,
  `Compression` with `Codec` and `Subblocks`, `Checksum`, `BlockLocation`, `FitsLayout`,
  `FitsStringPadding`). `WriteOptions::plan` never fails and reads no sample, no clock and no
  sink: what cannot be written is a finding (`Effect`, `Cause`, `Subject`, `Change`), and the
  plan answers `is_refused`, `samples_lossless`, `metadata_lossless`, `is_lossless` and
  `is_verbatim` from its findings alone, `WriteReport::is_conforming` beside them.
  `require_lossless` is the one strict form; a refused plan's error has the class of its first
  refusal. `WritePlan::residency` bounds what the writer will hold on a `SinkKind` under a
  `Supply`, as a `Residency` class and a byte count. The plan judges the settings (a setting of
  the other format; a digest without `checksum`; `Codec::Zstd` without `libzstd`; levels,
  subblock sizes and the creator statements out of range) and each image's sample format and
  scaling against the target. No function the reader calls changed, so no decoded output
  moves: the suite under `--all-features` and under `fits,xisf` passes as it did.
- The FITS half of the write plan, under `write` and `fits`. The plan lays out every header
  before it lists a finding: the HDU layout of each `FitsLayout`, with a `Note` where a reread
  reports keywords where the document does not state them; the keywords the writer owns,
  compared with the facts they state through the reader's own lexers, the first agreeing copy
  being the card; `INHERIT = T`, carried under `Conformance::Lenient` only where nothing of the
  primary reaches the extension through it that the document does not state; and every other
  keyword through the rule tiers, the records it becomes computed by `fits/encode.rs`, the one
  keyword layout function the plan and the writer share. Under `Strict` an item FITS 4.0 does
  not allow is left out, `Conformance`; under `Lenient` it is written and reported
  `NonConforming` when this crate's reader reads it back. The attributes and properties FITS
  has no home for are `NotWritten` unless they state the default a reread reports. Every size
  is computed in checked `u64`, and the output is measured against `WriteOptions::limits` as the
  reader measures it, one `Note`, `ReaderLimits`, per cap it exceeds. The reader's split of a
  card into value and comment (`split_value_comment` with `field`), and `comment_text` and
  `trim_end_lossy`, moved to `src/keyword_text.rs` with their bodies unchanged, so the plan asks that split of the records it lays out. No
  decoded output moves: no function the reader calls changed body, and the suite under
  `--all-features` and under `fits,xisf` passes as it did.
- The XISF half of the write plan, under `write` and `xisf`. The plan notes what an XISF
  output reports differently from the document: document keywords, which XISF writes under
  every image, keywords without a comment, which are written with an empty one, properties at
  both scopes, which a reread merges, and the `XISF:` `Metadata` properties the writer
  generates. Every keyword and property passes through the rule
  tiers, the image attributes are judged against XISF §11.5, and the block settings are resolved
  as they fall on each image. The header is counted by `xisf/encode.rs` without being rendered,
  and its closed bound `F + 20n` is the `H` of an XISF residency. Every size is computed in
  checked `u64`, and the output is measured against `WriteOptions::limits` as the reader
  measures it. The strict scalar predicates the plan uses sit beside the reader's lexers in
  `src/xisf/scalars.rs`, gated on `write`, and the XISF item size of a property type moved onto
  `PropertyType` with its body unchanged, so the plan and the reader read one table. No decoded
  output moves: no function the reader calls changed body, and the suite under
  `--all-features` and under `fits,xisf` passes as it did.
- The XISF writer, under `write` and `xisf`: a monolithic XISF unit on any sink, its header
  final when the writer opens. The header is rendered by the hand-written emitter of
  `xisf/encode.rs`, whose length pass and byte pass walk one structure, and its length and the
  first block position are the least fixed point of the layout, checked before the header is
  written: a step past `19n + 1` is the failed internal check `xisf-layout-convergence`, an
  `Io` naming no caller text. The header holds `Metadata` first, with `XISF:CreationTime` (the
  stated time or the clock read once by the opener, formatted in integer arithmetic),
  `XISF:CreatorApplication`, `XISF:CreatorModule` and, when stated, `XISF:CreatorOS`, then one
  `Image` per image in a fixed attribute and child order, each attribute only off its default
  and a stated integer `bounds` always, the keywords as `FITSKeyword` elements in FITS form
  with the document's after each image's own, and the properties at their scope. Pixel blocks
  are attached, uncompressed and little-endian, in document order, with zero bytes in
  every gap and positions measured from where the sink stood when the writer was built, so
  `finish` writes nothing beyond the flush. The other block settings, property blocks and
  `Normal` storage are not written by this version: an opener given one returns
  `Unsupported`. No decoded output moves: no function the reader calls changed, and the suite
  under `--all-features` and under `read,fits,xisf,checksum` passes as it did.
- XISF compression, under `write` and `xisf`: `Codec::Zlib` and `Codec::Lz4`, shuffled or not,
  each block written unsplit on a sequential sink. A compressed unit is held: each block is
  stored when its image completes and the header goes out at `finish`, its `compression`
  attribute and `XISF:CompressionCodecs` and `XISF:CompressionLevel` settled from what was
  stored. A shuffled image supplied whole with no converter is gathered into its shuffled
  block from the caller's samples; in runs or converted it is accumulated first. A block no
  encoder shrinks is stored as its own bytes, plain when unshuffled and shuffled under its
  `+sh` spelling when shuffled, with a `Note` on its image from `finish`. A
  stored segment longer than its input is the failed internal check `subblock-growth`. No
  decoded output moves: the reader's files are unchanged, and the suite under
  `--all-features` and under `read,fits,xisf,checksum` passes as it did.
- XISF subblocks, under `write` and `xisf`: `Subblocks::Auto`, `Whole` and `Bytes(n)` split a
  compressed block as the plan records, each subblock one encoder call and one stream, its
  `c,u` pairs stated in the `subblocks` attribute when there is more than one. No subblock
  exceeds 2^30 bytes, and a subblock that does not shrink is stored raw beside its neighbours,
  never merged with them. An unshuffled block's runs are converted straight into a subblock
  buffer, with no run buffer; a shuffled block supplied whole is gathered from the caller's
  samples a subblock at a time. No decoded output moves: the reader is unchanged, and the
  suite under `--all-features` and under `read,fits,xisf,checksum` passes as it did.
- XISF block checksums, under `write`, `xisf` and `checksum`: `Checksum::Sha1`, `Sha256`,
  `Sha512`, `Sha3_256` and `Sha3_512` digest every pixel block over the bytes as stored, the
  compressed and the raw subblocks concatenated in order, each subblock hashed as it is placed.
  The `Image` element states `checksum` as `name:digest` under the primary names of Table 9
  with the digest in lowercase Base16, and `XISF:ChecksumAlgorithms` states the name. A
  digested unit is held to `finish` on a sequential sink, compressed or not, since the header
  states each digest and a checksum without compression is not special-cased to stream after a
  hashing pass. A digest on a property block is not written by this version, which writes no
  property blocks. Without the `checksum` feature a plan that asks for a digest is `Refused`, `Build`.
  No decoded output moves: the reader is unchanged, and the suite under `--all-features` and
  under `read,fits,xisf,checksum` passes as it did.
- The XISF header reservation, under `write` and `xisf`: a compressed or checksummed unit on
  a seekable sink is not held. The opener writes a reservation of zero bytes, its length the
  least fixed point of the layout over the header with every value the stored bytes decide at
  its widest; each block streams as its image completes, at the end of the one before; and
  `finish` renders the header with the stored sizes, positions and digests, compares it with
  the reservation, and writes the signature and the header into it, at where the sink stood
  when the writer was built, then seeks back to the unit's end and checks the sink stands
  there. Until `finish` the unit's first sixteen bytes are zero, so an abandoned write is not
  an XISF file. The space a header leaves unused is zero bytes, and no number is padded to
  fill it. A rendered header longer than its reservation is the failed internal check
  `xisf-header-reservation`, an `Io` raised before the seek; a sink that does not stand at the
  unit's end after the write, as one opened for appending does not, is `Io`. A seekable sink
  stores the same blocks a sequential one does. No decoded output moves: the reader is
  unchanged, and the suite under `--all-features` and under `read,fits,xisf,checksum` passes
  as it did.
- XISF block alignment, under `write` and `xisf`: `WriteOptions::block_alignment` of 0 to 65,535
  in every header layout mode (a header written at open, a header held to `finish`, and a header
  patched into its reservation). A value of 0 or 1 attaches the blocks contiguously; from 2 up,
  and need not be a power of two, every attached block starts on a multiple of it counted from
  the start of the unit, the zero bytes between the header and the first block and between
  blocks making up the difference, and `XISF:BlockAlignmentSize` states the value. The
  alignment is part of the layout's fixed point: a reservation is sized at the widest
  positions rounded to the alignment, its first block begins where the reservation ends, and
  each later block at the end of the one before rounded up. The zero bytes of a gap are written
  from no buffer of their size; the header reservation, the one allocation that holds a gap, is
  counted by `WritePlan::residency` at its longest, as is the 16-byte preamble of every XISF
  header. No decoded output moves: the reader
  is unchanged, and the suite under `--all-features` and under `read,fits,xisf,checksum`
  passes as it did.
- XISF big-endian blocks and `Normal` pixel storage, under `write` and `xisf`:
  `WriteOptions::byte_order` of `Big` stores every pixel block most significant byte first, and
  an image whose `pixel_storage` is `Normal` stores its channels interleaved, pixel by pixel,
  in every location, header layout mode, codec, shuffle, subblock split and digest. `byteOrder`
  is stated as `big` for samples wider than a byte and for no other, and `pixelStorage` as
  `Normal` for an image that states it; a reread reports the storage stated. Interleaving
  reorders bytes and changes no sample. An image supplied whole with no sample converter is
  interleaved from the caller's planes, a few thousand samples at a time, and a shuffled one
  is gathered from them; one fed a row of every channel at a time holds one row of every
  channel; any other arrival is accumulated in an image-sized buffer reserved fallibly and
  released when the image completes, which `WritePlan::residency` counts, a converted image
  supplied whole among them. The openers refuse only an XISF unit with a block-valued property.
  No decoded output moves: the reader is unchanged, and the suite under `--all-features` and
  under `read,fits,xisf,checksum` passes as it did.
- Converters, under `write`: `WriteOptions::with_metadata_converter`, a named closure that
  edits the plan's copy of the document before any rule runs, and
  `WriteOptions::with_sample_converter` with `SampleConverter`, `Conversion` and
  `ConvertContext`. The plan finds what each metadata converter changed by comparing the
  document before and after it, and reports every change as `Converted` under its name; one
  that changes an image's geometry, sample format, scaling or feed order, or the image count,
  refuses the plan. Each image is offered to the sample converters in attachment order and the
  first answer other than `unchanged` decides: a `map` replaces the image's sample format with
  the function's output type, drops its scaling and its range unless the conversion states one,
  and removes or rewrites the `BITPIX`, `BSCALE`, `BZERO` and `BLANK` copies of its keyword list
  that no longer describe the samples; a `decline` refuses the image. `where_refused` narrows a
  converter to the images the target cannot hold as described. The three built-in converters
  are `SampleConverter::normalize`, the reader's own normalization through `Normalizer`, and
  `physical_f32` and `physical_f64`, each sample's physical value through the function
  `Normalizer` calls. A converted image is never lossless, and the residency adds the conversion
  scratch once per writer. No decoded output moves: `src/normalize.rs` and every function the
  reader calls are unchanged, and the suite under `--all-features` and under `fits,xisf` passes
  as it did.
- The conversion stage and the sample observer, under `write`. The writer applies the function
  the plan resolved for an image to every run on its way in, through a 256 KiB scratch, and
  stores what it returns. `SampleObserver` has two taps, `before_conversion` and
  `after_conversion`, each shown a `SampleRun` (`image`, `channel`, `range`, `samples`) that
  lies in one channel: every accepted sample once at each tap, in the order supplied, as
  supplied and then in the written format. `Writer::with_observer` lends an observer to an
  unobserved writer from the next accepted run on, and `finish` drops an owned one. A panic in
  the conversion function or an observer poisons the writer. No decoded output moves:
  `src/normalize.rs` and every function the reader calls are unchanged, and the suite under
  `--all-features` passes as it did, `tests/normalization.rs` included.
- Constructors on the shared metadata types, under `write`: `Keyword::string`,
  `Keyword::literal`, `Keyword::commentary` and `Keyword::with_comment`; `Property::new`,
  `Property::block`, `Property::with_bytes`, `Property::with_comment` and
  `Property::with_format`; `BlockBytes::new`; `Cfa::new` and `Cfa::with_name`;
  `Resolution::new`; and one setter per parameter of `DisplayFunction`. They validate nothing:
  what a value may hold is the writer's to judge.
- `Codec::Zstd` written under a `libzstd` feature, off by default and the one feature that
  compiles C: the optional `zstd` crate, with its Rust allocator shim, binds the bundled
  libzstd 1.6.0 and stores one frame per subblock at levels 1 to 19, `zstd` and `zstd+sh`.
  The opener creates libzstd's context before it writes a byte, and a refused allocation libzstd
  asks for is `Io` with `ErrorKind::OutOfMemory` from the call that asked, the writer poisoned,
  never the raw fallback. No level sets a window above the reader's default `zstd_window_bytes`.
  Without the feature a zstd plan is refused at step 2b as before, and every build with `xisf`
  reads zstd through `ruzstd`. No decoded output moves: the reader is unchanged, and the suite
  under the default set, under `--features libzstd` and under `read,fits,xisf,checksum` passes
  as it did, with libzstd's frames reread through `ruzstd`.
- The writing examples, in `examples/write/` and declared in `Cargo.toml`, each with directions
  as its required features and never a format: `10_streamed_copy` and `11_converters` need
  `read` and `write`; `08_write_image`, `09_lossless_query`, `12_multi_image`, `13_xisf_codecs`
  and `14_sample_hooks` need `write` only. An example run on a build that lacks a format prints the `Cause::Build`
  finding for it and carries on with the format that is built.
- The converter tool, `examples/write/convert.rs`: `cargo run --example convert` copies frames
  between FITS and XISF through one `WriteOptions`, with no dependency of its own.
- `tools/run-examples.sh --synthetic`, which runs the examples that take no frame and then the
  converter tool over what they wrote, with no corpus variable set. The `build-test` job runs
  it. Without `--synthetic` the script's corpus sweep adds rows for `10_streamed_copy`,
  `11_converters` and the converter tool, the writing examples that take a frame, and
  `tests/write_examples.rs` runs every writing example over frames built in the test source.
- The maintainer-local validators of written output: `tools/validate-xisf-schema.sh` fetches
  the published XISF 1.0 schema into the gitignored `reference/` and runs `xmllint --schema`
  over the headers of the conformance fixtures, and `tools/independent-decode.py` decodes the
  zlib and lz4 subblocks of written units with the system's zlib and liblz4. The `#[ignore]`d
  tests of `local_validators` in `tests/conformance_write.rs` write their units, and those for
  `fitsverify`; `CLAUDE.md` and `CONTRIBUTING.md` give the commands, PixInsight among them.
  Neither tool is a dependency of any lane.

### Documentation

- The README and the crate documentation describe a reader and a writer. The crate
  documentation is an overview and one chapter per direction, `src/reading.md` under `read` and
  `src/writing.md` under `write`; the writing chapter states the write contract (the writer
  writes what the caller states, the losslessness query, the conformance setting, the residency
  table and the versioning of written output), and its example and the README's writing section
  are doctests. The pure-Rust paragraph names the default feature set.
- The library design states that `Limits` bounds no writer input, its versioning paragraph
  gains the clause on written output, and its *Documentation* criterion covers the write
  contract. `CLAUDE.md` and `CONTRIBUTING.md` give the release rule its question about written
  output and carry the local-verification block of every lane, and `tests/COVERAGE.md` maps the
  five write invariants, W1 to W5, to their criteria.
- The library design records the XISF writer's amendments: the keyword-synthesis rule gains the
  writer's stated exception (structure and the generated `Metadata` properties), writing leaves
  the Declined column of the format support matrix, the ruling that tolerates a missing
  `Metadata` keeps its ruling without its decode-only argument, § Testing mechanics says the
  header-length fixed point is production code graded by its own criterion while reader
  fixtures stay hand-built, and the preview entry of § Deferred and out of scope notes that a
  `Thumbnail` does not survive a conversion.
- The library design's Discipline 1 covers the writer's forward shuffle beside the reader's
  unshuffle, and `docs/implementation-decisions.md` gives the equal-length reading its
  writer's side and records that the dependency scan covers the encoders.
- The library design's § Layering gives layer 1 its two directions and says when the writer
  reaches layer 2, and its § Module layout gives the ban on format modules in
  `src/normalize.rs` its converse: no write module names `Normalizer` except
  `src/write/sample_convert.rs`. `docs/intentional-patterns.md` says the same under the
  normalization line, with why the conversion loop holds no reduction.
- The library design states the property-block amendments the property-blocks design records:
  the fetches in the API diagram, the forward-only rule for property blocks, block-stored values
  in the format support matrix, the two caps, the seventh fuzz target and its oracle term, I4
  for property-block buffers, and the deferred entries on raw block bytes and on decoding block
  values.
- The README and the crate documentation describe block-valued properties, the two fetches and
  the two caps.
- The library design names `libzstd` as the single exception to the pure-Rust rule, outside the
  default graph: its three crates and their BSD licences, the optional `zstd` row and its MSRV,
  `ruzstd` decode-only, the `libzstd` lane, and no C dependency in the default set. The README
  and the crate documentation describe the feature.
- The corpus tier fetches every property block in the corpus, reproducing the counts of the
  property-blocks design's § Problem: `corpus::every_property_block_fetches_and_the_counts_hold`.

## [0.4.1] — 2026-11-10

**Decoded output does not move.** The one library change reuses buffers across reads. Every
reused buffer is handed over zeroed at exactly the length a fresh one had, and codec states are
reset as before, so no arithmetic, cap, error class or validation order changed. Compared: the
full suite under `--all-features` and under `fits,xisf`, including the exhaustive
`tests/normalization.rs`. `a_reused_working_set_changes_no_bits` reads 23 positions (checksummed,
multi-subblock zstd and abandoned reads among them) on a reused reader and on a fresh one, and
compares them bit for bit. A cross-revision digest comparison decoded every XISF position in the
corpus with 0.4.0 and with this release, under each `EqualLengthSubblocks` reading: 1391 files and
2788 positions across the two readings, 2766 of them decoded, 0 digests and 0 error classes
changed. The corpus tier passes, and every example ran clean over 32 corpus frames. Peak resident
memory, measured on Linux: 40 KiB above baseline for a 25 MP FITS against the 25 MiB allowed, and
8.4 MiB for a compressed XISF against 26.8 MiB, the maximum over three runs — both as in 0.4.0.
Each fuzz target ran one minute without a finding.

### Fixed

- **An XISF image reached through many `<Reference>` elements is no longer decoded with one
  working set per occurrence.** Each read built its codec state, row buffer, scratch and, for a
  block decoded whole, its stored and decompressed bytes afresh: about 46 kB for zlib, 530 kB for
  LZ4 and 930 kB for zstd, from twenty bytes of input per reference. A reader keeps the last
  read's working set and reuses it when the next read fits it whole. A read that does not fit
  releases all of it before sizing anything, and builds its own as a reader keeping nothing
  would. A repeat read of the same block costs nothing further on a zlib, zstd or uncompressed
  stream, and 40 bytes on a block decoded whole.

### Changed

- **An XISF reader holds its last read's working set until the next pixel read begins, or until
  it is dropped,** rather than releasing it at `next_image`. For a block decoded whole, that
  includes the decompressed block. Peak memory is that of a reader keeping nothing for the same
  reads, plus at most one row staging buffer and one chunk of scratch on blocks decoded whole or
  held a subblock at a time. Dropping the reader returns the memory.

### Documentation

- `Reader` states how long it holds a read's working set and the peak bound above. The design
  document's § Fuzzing records why the fuzz targets hold their destination across images, why the
  `decode_alloc` oracle charges each occurrence rather than one ceiling, and what a read costs
  once reused.

## [0.4.0] — 2026-10-18

Revision 2 of the XISF 1.0 specification document (version 1.02, October 2026) defines how a
compressed data block stores a subblock that cannot be reduced: a pair in `subblocks` whose
compressed and uncompressed lengths are equal holds its bytes uncompressed, and every other pair
decompresses to exactly its uncompressed length. The format version is still 1.0. This release
reads blocks as Revision 2 states, and its citations follow Revision 2's numbering.

**Decoded output moves, for one input shape only:** a compressed block holding a subblock whose
two lengths are equal, or an unsplit compressed block stored at exactly its uncompressed size.
0.3.1 decompressed such a pair; 0.4.0 copies it, as §10.6.1 requires. A pair a Revision 2 encoder
stored uncompressed — which PixInsight 1.9.6 and later write for incompressible data, and which
0.3.1 refused as `Malformed` — decodes. A pair an earlier encoder compressed to exactly its own
length decodes to its stored bytes under the default, and to its decompressed bytes under the
opt-in `EqualLengthSubblocks::TryDecompress`. Every other pair is read as before. That shape is
graded by `tests/uncompressed_subblocks.rs` on every codec, shuffled variant and route under both
readings, and nowhere else does output move. A cross-version digest comparison decoded every
corpus position with 0.3.1 and with this release, under each reading: 1574 positions, 1443 of
them decoded, 0 classifications, 0 digests and 0 reported granularities changed. The corpus holds
no equal-length pair, all 1157 compressed files having been written by PixInsight 1.9.4 or by no
named writer, so that comparison shows that no other block shape moved rather than grading the
shape that did. The exhaustive `tests/normalization.rs`, the XISF-against-FITS differential over
the `xisf_variants` set and `corpus_native_samples_match_fitsrs` agree as in 0.3.1.

The sweep reads 1566 files: 1446 decode and 120 decline, every decline the tile-compressed image
0.3.1 declines. The 120 `fpack_variants` are each a clean `Unsupported`, the masters walk their
images, 66 files agree across the open, sequential and seekable entry points, and every example
ran clean over 32 corpus frames. Peak resident memory, measured on Linux: 40 KiB above baseline
for a 25 MP FITS against the 25 MiB allowed, and 8.4 MiB for a compressed XISF against
26.8 MiB, the maximum over ten runs — both as in 0.3.1. Each XISF fuzz target ran two minutes
under both readings without a finding.

Minor rather than patch on two counts, either of which would be enough: decoded output moves
for the shape above, and the deprecated `*_with_limits` constructors reach their removal line.

### Breaking

- **Equal-length subblocks are read as uncompressed** (above). A caller holding files an
  encoder compressed every subblock of, where one happened to compress to exactly its own
  length, sets `DecodeOptions::with_equal_length_subblocks(EqualLengthSubblocks::TryDecompress)`.
- **`Reader::open_with_limits`, `Reader::sequential_with_limits` and
  `Reader::seekable_with_limits` are removed**, as their 0.3.1 deprecation stated.
  `DecodeOptions::from(limits)` finished by `open`, `sequential` or `seekable` builds the same
  reader under the same caps.

### Added

- **`EqualLengthSubblocks`** and `DecodeOptions::equal_length_subblocks`, set through
  `with_equal_length_subblocks`. `Uncompressed`, the default, is Revision 2's reading.
  `TryDecompress` is §10.6.1's *may* for files earlier encoders wrote: a non-empty equal-length
  pair is held whole and decompressed, its result used only if the codec ends after exactly the
  pair's uncompressed length, and its stored bytes used otherwise; a cap the attempt trips is
  `LimitExceeded`. It is a repair, and the one place the crate chooses between two readings of
  the same bytes, so it is opt-in: a damaged pair of equal lengths reads as stored bytes without
  an error unless the block declares a checksum. A framed block holding such a pair reports
  `Granularity::Block` — `WholeImage` when unsplit — and costs one held subblock rather than the
  block, and a failed attempt allocates nothing.

### Fixed

- **A subblock list's trailing pairs are decompressed on the streaming walk.** The streaming walk
  opened a subblock only when it needed output, so a trailing pair owed no bytes was never
  checked, while the walk an embedded, checksummed or shuffled block takes refused one that was
  not a stream. **This changes what is accepted:** such a block is `Malformed` on every route,
  which is what the other walk already answered. The planar `select_channel` early stop, which
  reads only the selected channel's rows, is unchanged.
- **An empty `(0,0)` subblock decodes on every codec.** It is an uncompressed subblock of zero
  bytes. zstd and LZ4 refused it as `Malformed`, except as a trailing pair on the streaming walk,
  which never opened it.

### Documentation

- **Citations retargeted.** Revision 2 inserts §10.6.1 and renumbers §10.6.1–§10.6.10 to
  §10.6.2–§10.6.11, and inserts §2.1. Every citation in the crate, its tests and its documents
  follows, and `reference/README.md` records the Revision 2 build as the one they were checked
  against. Released entries below keep their Revision 1 numbers, marked as such.
- The design document, implementation decisions, intentional patterns, README, crate docs and
  threat model state the Revision 2 rules, and the design document records the option's
  carve-out from report, don't interpret, with the two rejected alternatives: the repair on by
  default, and holding the whole block rather than one subblock.

## [0.3.1] — 2026-10-18

**Decoded output does not move.** No change in this release touches the normalization primitive
or any sample path: the fix changes only the class of error a failing source is reported with,
and the rest adds an options type and deprecates three constructors. Compared: the full suite
under `--all-features` and under `fits,xisf`, and the corpus. The sweep reads 1566 files: 1446
decode and 120 decline, every decline the tile-compressed image 0.3.0 declines. The 120
`fpack_variants` are each a clean `Unsupported`, the masters walk their images, 66 files agree
across the open, sequential and seekable entry points, the XISF variants agree with the FITS
frames they came from, and `corpus_native_samples_match_fitsrs` agrees with the independent
decoder. Every example ran clean over 32 corpus frames. Peak resident memory, measured on Linux:
40 KiB above baseline for a 25 MP FITS against the 25 MiB allowed, and 8.4 MiB for a compressed
XISF against 26.8 MiB, the maximum over ten runs — both as in 0.3.0.

### Fixed

- **A source failing mid-block is reported in its own class.** The zlib, zstd and
  LZ4-by-subblocks paths pull the source through the codec, which turned a failed read into its
  own complaint about its input: a broken pipe partway through a compressed block came out
  `Error::Malformed`, so a batch loop following § Errors skipped the frame and walked on into a
  source that had already failed. It is `Error::Io` carrying the source's own `std::io::Error`,
  kind and text intact, as uncompressed rows, materialized blocks and FITS already reported it.
  A seek inside the block that the source refuses keeps that class too. A truncated block is
  still `Malformed`.

### Added

- **`DecodeOptions`**, everything a `Reader` is told at construction, in one `Copy`,
  `#[non_exhaustive]` value. It carries the `Limits`, is built from `DecodeOptions::default()`
  or `From<Limits>` and chained through `with_limits`, and is finished by its source in the
  manner of `std::fs::OpenOptions`: `options.open(path)`, `options.sequential(source)`,
  `options.seekable(source)`. The finishers take `&self`, so one value serves a batch.
  `Reader::options` reports what is in force. `Limits` derives `Hash`.

### Changed

- **`Reader::open_with_limits`, `Reader::sequential_with_limits` and
  `Reader::seekable_with_limits` are deprecated** in favour of
  `DecodeOptions::from(limits).open(path)` and its two siblings. Each is a one-line wrapper over
  the finisher, so the spellings cannot disagree while both ship, and a test asserts they apply
  the same options. They are removed at 0.4, which `tests/deprecations.rs` enforces.

### Documentation

- The design document's dispatch passage stated that the specification says nothing about
  byte-level framing and never mentions `zstd`. Revision 1 fixes all three container shapes —
  the zlib format, the LZ4 block format without frame headers, and one Zstandard frame per
  subblock — and the passage cites them, keeping the attachment bytes as corroboration. Its
  `item-size` row gains `zstd+sh` beside the other three shuffled codecs.

## [0.3.0] — 2026-10-17

**Decoded output moves, for one shape only:** an XISF unit with an attached block, read through
`Reader::seekable` from a cursor that is not at offset 0. Such a unit decoded the bytes in front
of it as its pixels; it decodes its own. That shape is pinned by two regression tests that failed
before the fix. Every other input decodes the same bits, and every comparison that would show
movement agrees: the exhaustive `tests/normalization.rs`, the XISF-against-FITS differential over
the `xisf_variants` set, and `corpus_native_samples_match_fitsrs`, which grades native samples
against an independent decoder. The corpus is read from offset 0, the shape that does not move,
and both differentials grade against references outside this crate, so agreement there is
agreement with what 0.2.3 produced.

The corpus sweep reads 1566 files: 1446 decode and 120 decline, every decline a tile-compressed
image this version states it refuses. The 120 `fpack_variants` are each a clean `Unsupported`,
the masters walk their images, 66 files agree across the open, sequential and seekable entry
points, and the 1080 XISF variants agree with the 6 FITS frames they came from within the stated
tolerances. Peak resident memory was measured on Linux rather than skipped: 40 KiB above baseline
for a 25 MP FITS against the 25 MiB allowed, and 8.4 MiB for a compressed XISF against 26.8 MiB,
both as in 0.2.3. The second is the maximum over repeated runs: the test samples every 2 ms and
can miss the decode's short-lived scratch buffer, reading about 80 KiB instead, at 0.2.3 as here.

Minor rather than patch on two counts, either of which would be enough: the fix moves decoded
output for an input a previous release decoded, and the deprecated `Reader::header` reaches its
removal line.

### Breaking

- **`Reader::header` is removed**, as its 0.2.1 deprecation stated. `Reader::current_header`
  returns the same header, and reports asking before the first `next_image`, or after the walk
  ends, as `Error::InvalidRequest` rather than `None`. Where an `Option` is still wanted,
  `reader.current_header().ok()` is the same value; inside the documented
  `while reader.next_image()? { … }` loop, `?` is.

### Fixed

- **A seekable source begins where its `Reader` is built.** `Reader::seekable` measured
  positions from the underlying stream's first byte, while `Reader::sequential` counts from the
  cursor it is handed. For a frame that is one member of a larger stream — a container member,
  or a source the caller has read a prefix of — an XISF attachment position, which is an offset
  within the unit, was read from that offset of the stream: whatever preceded the unit decoded
  as pixels, with `Ok`, past both the header-region rule and the length cross-check. Both source
  modes measure positions and the length from the construction cursor. **This moves decoded
  output** for that shape. `Reader::open` and a fresh `Cursor` start at offset 0 and are
  unaffected. FITS decodes the same bits from any origin; its error text reports offsets from the
  frame's start rather than the stream's.

### Added

- **`SECURITY.md`.** Vulnerabilities go to `security@macourteau.dev`, and the threat model the
  crate is reviewed against is linked from it.

## [0.2.3] — 2026-09-17

Decoded output does not move. No change in this release touches the normalization primitive or
any sample path — the two behavioural changes are in header-attribute parsing and in an error
path — and every comparison that would show movement agrees: the exhaustive
`tests/normalization.rs`, the XISF-against-FITS differential over the `xisf_variants` set, and
`corpus_native_samples_match_fitsrs`, which grades native samples against an independent
decoder. Both differentials compare against references outside this crate, so agreement is
agreement with what 0.2.2 produced.

The corpus sweep reads 1566 files: 1446 decode and 120 decline, every decline a tile-compressed
image this version states it refuses. The 120 `fpack_variants` are each a clean `Unsupported`,
the masters walk their images, and 66 files agree across the open, sequential and seekable entry
points. Peak resident memory was measured on Linux rather than skipped: 40 KiB above baseline
for a 25 MP FITS against the 25 MiB allowed, and 8.4 MiB for a compressed XISF against 26.8 MiB.

Revision 1 of the XISF 1.0 specification document (version 1.01, September 2026) settles both.
It does not change the format version, and it states that every unit valid under the original
document remains valid.

### Fixed

- **§8.3.3's lowercase non-finite float spellings are accepted.** The grammar admits seven
  non-numeric spellings, not three: alongside `NaN`, `+Inf` and `-Inf`, a decoder *must* accept
  `nan`, `-nan`, `inf` and `-inf`. The case distinction is narrower than it looks — a sign is
  mandatory on `Inf` and forbidden on `+inf` and `+nan` — so `NAN`, `INF`, `Inf`, `+inf`,
  `+nan` and `-NaN` are still refused. **This changes what is accepted**, and on two elements
  it changes what is declined: a `Resolution` or a `DisplayFunction` carrying one of these
  spellings declined the whole frame, so conforming files were refused outright. `offset="inf"`
  is now reported rather than declined, §11.5.2's constraint being "greater than or equal to
  zero"; `-inf`, `nan` and `-nan` remain outside it. A `bounds` endpoint is unaffected either
  way — a non-finite one is caught by the range validity rule stated on `k`. No sample decodes
  differently, the inputs affected being ones that previously decoded nothing at all.
- **A checksum this build cannot verify declines its position instead of failing the unit.**
  §7 separates an unsupported feature from a malformed file: the affected object becomes
  unavailable and the rest of the XISF unit stays accessible. An embedded block's contents are
  read during the header parse, so without the `checksum` feature one such block anywhere in a
  unit failed construction and took every other image with it. **This changes what is
  declined** in builds without that feature, and nothing in the default build. A digest that
  does not match still fails the unit outright, which is what §10.5 asks for.

### Changed

- **Documentation throughout states the rules Revision 1 settles**, in place of the gaps they
  were argued from. `zstd` is a standard codec that §10.6 recommends and §7.2 requires of a
  baseline decoder, rather than an extension read because writers emit it — and the attribute
  syntax this crate established by reading attachment bytes is what §10.6.9/§10.6.10
  (Revision 1 numbering) specify. §10.5 requires SHA-1, SHA-256 and SHA-512 of every
  decoder, its "claiming support" qualifier applying to encoders, so a build without the
  `checksum` feature is not a baseline decoder; this is now stated rather than described as a
  free narrowing. Ignoring unrecognized elements and attributes is §7's rule rather than this
  crate's reading of a silence.
- **Citations retargeted** (Revision 1 numbering). Revision 1 renumbers three things: white
  space from §8.3.4 to §8.3.5, the CFA `pattern` table from Table 15 to Table 18, and —
  because the colour-space transformations moved to the new normative Annex B — every
  equation after §8.5.4, downward. The range map is Equation [4] where it was [18], the
  identity display function [9] where it was [23], the byte-shuffling transform [19]-[21]
  where it was [33]-[35]. The top-level sections did not move.

## [0.2.2] — 2026-08-28

Decoded output does not move. The 1080-variant XISF-against-FITS differential over 41.8 billion
pixels, the 1542-frame corpus sweep and the `fitsrs` differential all agree with 0.2.1 sample for
sample — which is the comparison that matters here, every XISF frame reaching its pixels through
the header parser this release rewrites.

### Changed

- `quick-xml` 0.42. It decodes to `str` at the parser rather than handing out bytes, so the XISF
  header walk reads names and values as text throughout. The crate's own UTF-8 check for element
  and attribute names goes with it: the parser performs that check now, and the rule it enforced
  moves to the reader boundary, where one arm states the reason in this crate's own words rather
  than the dependency's.
- **Invalid UTF-8 in a namespace URI or in a prefix is `Malformed`.** Those two surfaces went
  through a lossy conversion, which the parser's own decode now precedes and forecloses. §9.5
  fixes the header encoding as UTF-8 and § XISF decisions makes invalid UTF-8 `Malformed`, which
  is what the name, text, CDATA and attribute-value paths already reported; these two were the
  exceptions. **This changes what is accepted** on those surfaces alone — a header carrying such
  a byte is refused rather than read through a substituted character — and no sample decodes
  differently.

The MSRV is unaffected: `quick-xml` 0.42 declares 1.86 against this crate's 1.88.

## [0.2.1] — 2026-08-28

Decoded output does not move. No change in this release touches the normalization primitive
or any sample path.

### Fixed

- A `HIERARCH` card whose keyword-name field held nothing but non-ASCII whitespace was accepted
  as an ordinary keyword named `HIERARCH`, carrying bytes outside `0x20`–`0x7E` into the comment
  field, which tolerates them — while the identical bytes beside a real word were a hard error.
  The cause was a Unicode predicate deciding a byte-oriented format's rule: `split_whitespace`
  treats `U+00A0` as whitespace, so the field was discarded as blank before the character set
  was checked. The character set is now checked first. **This changes what is accepted**: such a
  card is `Error::Malformed`, which is what § Header character set specifies for a keyword-name
  field. No sample decodes differently.

### Changed

- `Bounds::CallerSupplied` and `Granularity::Block` no longer carry `#[non_exhaustive]` on the
  variant. Both are reported by the decoder and never accepted as input, so no production caller
  constructs one, and the annotation charged its whole cost to downstream test doubles, mocks and
  fuzz harnesses. The enums keep theirs, so adding a *variant* remains additive. Removing it only
  relaxes a restriction, so this breaks nothing.
- `Reader::header` is deprecated in favour of `Reader::current_header`. Its `None` reports a
  caller error — asking before the first `next_image` — which `current_header` states as
  `Error::InvalidRequest`. Both return the same value while both exist, and a test asserts it.

### Documentation

- This file. The published crate carried no history at all: `/docs` and `CLAUDE.md` are excluded
  from the tarball, so a consumer without the repository checked out had nothing to migrate
  against.
- Three rustdoc references to files under `docs/` are absolute links rather than relative paths.
  `/docs` is excluded from the published tarball, so the relative form pointed at nothing for
  anyone reading the crate on crates.io or docs.rs.

## [0.2.0] — 2026-08-28

**Decoded output does not move.** Verified twice, by independent means: a cross-revision digest
comparison over 879 corpus positions reported 0 bits moved and 0 classifications changed, and a
re-run of the public-archive validation over 163 archive frames found all 410 decoded positions
byte-identical to 0.1.1 by SHA-256, and byte-identical to independent reference decoders.
A downstream consumer reports a third, independent confirmation on the FITS side: its golden
checkpoint replays, graded against a locally-compiled C oracle, were byte-identical across the
same bump. That evidence is theirs rather than reproducible from this repository, and it
corroborates the two above rather than standing in for either.

The surface a caller meets, reshaped once while that is still cheap.

### Breaking

- `Bounds` variants carry the validated `SampleRange` their producers already build, instead of
  unlabelled `f64` pairs every tier-3 caller had to revalidate against a branch no producer can
  reach.
- `Range` is `SampleRange`, because `Chunk::range` returns `std::ops::Range` a few lines away in
  the same loop and the crate had been aliasing internally to hold both.
- `Header::get` is `Header::keyword`, named for the surface it searches, like `Header::property`
  beside it.
- `Reader::with_bounds` is `Reader::set_bounds`: `with_` is the builder prefix `Limits` uses, and
  this is a fallible setter whose sibling is `select_channel`.
- `KeywordIter` and `PropertyIter` are newtypes rather than aliases for `std::iter::Chain`, which
  had pinned the number of internal pieces into the public contract and forfeited
  `ExactSizeIterator` over an O(1) length.
- Each public item has one path rather than two: the modules are private and the items are
  re-exported at the root.
- `Source`'s methods sit on the sealed trait, so the rendered page shows only what a caller can
  use.

### Added

- `Reader::normalizer` and `Chunk::normalize_into`, which make tier 3 *plus normalization*
  reachable. The design document promises a caller can normalize a chunk with the same primitive;
  until now the private ones meant the streaming-equals-whole-buffer test graded a verbatim copy
  of the shipped code rather than the code.
- `Reader::current_header`, which returns the header a caller has already established is there.
- `Format`, reporting which container a file is. Seven accessors had been documenting it sideways
  through their own `None` conditions.
- `Header::property`, `Header::geometry`, `PropertyValue::as_str`, `Reader::destination_len`,
  `Reader::read_samples`, `Reader::is_seekable`, `SampleSlice::iter_f64` with the named `F64Iter`
  cursor, `Error::decline_class`, `Error::is_invalid_request`, `impl From<&DeclineReason> for
  Error`, `as_str` and `Display` across the reported enums, `Image::into_parts` and
  `AsRef<[f32]>`, and `Limits::with_*`.
- Every one of the eighteen fallible public items carries an `# Errors` section.

### Fixed

- The XISF materializing path reused one codec state across a block's subblocks, so a
  multi-subblock block decoded wrongly after the first.
- A subblock's input buffer was sized by the whole block rather than by the subblock: a 139,513
  byte input allocated 311,935,184 bytes through zlib, and zstd had the same defect.
- Ancillary XISF elements report or decline; none is silently repaired.
- The XISF XML walk resolves namespace prefixes in constant rather than quadratic time — 284× on
  a 7.4 MB header — and refuses a truncated document rather than reading past it.
- A FITS card's value carries its kind, and the sizing keywords are read once.

### Changed

- The crate description states that it is pure Rust, which its dependency graph was verified to
  be.
- The release lane runs the test suite before it publishes.
- The README states which FITS and XISF forms are supported, and how each is tested.

## [0.1.1] — 2026-08-22

Decoded output does not move: no file under `src/` changed.

### Changed

- The repository is `astroframe-rs`, matching the `-rs` suffix its siblings carry. The published
  crate remains `astroframe`. Documentation links point at the new path, and the crates.io
  Trusted Publishing configuration — which matches on repository name — was recreated against it,
  a rename having otherwise broken publishing silently.

## [0.1.0] — 2026-08-22

Initial release: a decode-only reader for FITS 4.0 and XISF 1.0 astronomical image frames,
written from the two specifications alone and verified against real files.

Three tiers — header-only, whole-image decode, and chunked streaming — over one normalization
primitive shared by both containers, so the two formats cannot drift apart. Every limit is a
documented cap, a frame the crate cannot decode under its stated rules is an error rather than a
best guess, and a position this version does not handle is *declined* with a class and a reason
while the walk continues.

[0.5.1]: https://github.com/macourteau/astroframe-rs/releases/tag/v0.5.1
[0.5.0]: https://github.com/macourteau/astroframe-rs/releases/tag/v0.5.0
[0.4.1]: https://github.com/macourteau/astroframe-rs/releases/tag/v0.4.1
[0.4.0]: https://github.com/macourteau/astroframe-rs/releases/tag/v0.4.0
[0.3.1]: https://github.com/macourteau/astroframe-rs/releases/tag/v0.3.1
[0.3.0]: https://github.com/macourteau/astroframe-rs/releases/tag/v0.3.0
[0.2.3]: https://github.com/macourteau/astroframe-rs/releases/tag/v0.2.3
[0.2.2]: https://github.com/macourteau/astroframe-rs/releases/tag/v0.2.2
[0.2.1]: https://github.com/macourteau/astroframe-rs/releases/tag/v0.2.1
[0.2.0]: https://github.com/macourteau/astroframe-rs/releases/tag/v0.2.0
[0.1.1]: https://github.com/macourteau/astroframe-rs/releases/tag/v0.1.1
[0.1.0]: https://github.com/macourteau/astroframe-rs/releases/tag/v0.1.0
