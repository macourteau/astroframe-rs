# Intentional patterns

Code in this crate that looks wrong, or looks like it wants simplifying, and is neither.
If you are here because a line offended you or a linter, read the entry before changing it.

## The normalization line

`src/normalize.rs` computes a normalized sample as three steps with the casts exactly where
they are written:

```rust
let physical: f64 = bscale * raw.widen() + bzero;      // or raw.widen(), unscaled
let shifted:  f32 = (physical - self.range.lo) as f32;
let product:  f32 = shifted * self.range.k;            // k : f32 = 1.0 / ((hi - lo) as f32)
```

**The idiomatic line is `raw as f32 / 65535.0`. It compiles, it is shorter, and it is a
different function.**

Division is correctly rounded: one rounding. The form above has two — the reciprocal is
rounded when `k` is built, then the product is rounded. Measured over every input:

| Sample format | Levels where the two forms differ | Max distance |
| --- | --- | --- |
| `UInt8` | **126 of 256 (49.2%)** | 1 ULP |
| `UInt16` | 512 of 65 536 (0.781%) | 1 ULP |

At 16-bit level 257 the two give `3.921568393707e-03` (multiply) and `3.921568859369e-03`
(divide). A difference of exactly that class has been measured to shift frame medians in a
downstream measurement pipeline — 4 of 17 frames on one such comparison.

This crate performs the first floating-point rounding in any pipeline built on it, so the
decoded bits are part of the public API: a release that changes one ULP of output for an
input it previously decoded is a breaking change. `tests/normalization.rs` fails in plain numbers if the form
is changed — it asserts the *count* of divergent levels, not merely that the current
implementation matches itself.

The writer reaches this line through one file. No write module names `Normalizer`, or anything
of `normalize.rs` beyond `SampleRange`, `Sample` and `Scaling`, except
`src/write/sample_convert.rs`, whose built-in converters call `Normalizer::normalize` and the
step 1 function it calls, and a grep in the CI `greps` lane holds that. The conversion loop
there is element-wise and holds no reduction: one sample in, one sample out, the function
called once per sample, so no cut of an image into runs changes what is written, and nothing in
the loop accumulates across samples where a reordering could move a bit.

### Five smaller things in the same lines, each load-bearing

- **`(hi - lo) as f32` — the cast is not redundant.** Narrowing the width and then taking
  the reciprocal is bit-identical to taking the reciprocal in `f64` and narrowing the
  result. Taking the reciprocal of the **un-narrowed `f64`** width is not: it disagrees on
  roughly a quarter of widths. A declared `bounds` pair can be any width at all, so this is
  reachable on ordinary files.
- **`k` is built once per image, never per sample.** Not an optimization — a per-sample
  `1.0 / width` would be the same value, but a per-sample *divide* would not.
- **Step 2 narrows to `f32`, step 3 stays there.** For a float source with a nonzero
  declared `lo`, an `f32` subtraction differs from the `f64`-then-narrow one by a ULP.
  There is no `f64` left after step 2, which is also how the clamp comes to be in `f32`.
- **No `mul_add`, and no fused helper of any kind.** An FMA rounds once where the contract
  needs two roundings. This extends to `algebraic_*`, `powi`, `to_degrees` and
  `to_radians`; the lint lane greps for all of them, across the vendored dependency tree as well as
  this crate.
- **The unscaled step-1 spelling is a genuine identity, not an arithmetic no-op.** Writing
  it as `1.0 * x + 0.0` to match the scaled path would invite someone to simplify the
  *scaled* path in the other direction. The two spellings differ on no observable output —
  the only value on which they differ is `-0.0`, whose sign step 3's zero normalization
  removes anyway.

### The saturating clamp is not `clamp()`, `min()` or `max()`

```rust
if product.is_nan() { product }
else if product < 0.0 { 0.0 }
else if product > 1.0 { 1.0 }
else { product }
```

`f32::clamp` and a `min`/`max` pair both fold NaN to a bound. A NaN pixel is a real signal —
a masked or dead pixel — and turning it into black data is quiet fabrication that propagates
into statistics as a real measurement. So NaN is preserved, and the output invariant is
"finite samples lie in `[0,1]`", not "all samples lie in `[0,1]`".

`±Infinity` does saturate, to `1.0` and `+0.0`, which is what the ordered comparisons above
give for free.

### The trailing `if clamped == 0.0 { 0.0 } else { clamped }` is not dead

It removes a negative zero. Two paths reach one and the clamp closes only the first: a
sample below `lo` gives a negative product the clamp brings to the low bound, while a stored
`-0.0` with `lo == +0.0` passes the clamp untouched, `-0.0` not being *below* `+0.0`. Every
pixel comparison in this crate's tests is `f32::to_bits()`, under which `-0.0 != +0.0`, so a
stray sign bit is a test failure a `==` comparison would have hidden.

## Header-derived text is `Arc<str>`, never `String`

Every text a header parser lifts out of a file and puts in a reported value is shared, not
owned: `Keyword`'s packed buffer, `Header::image_id` and `image_uuid`, `Cfa::pattern` and
`name`, `Property`'s `id`/`format`/`comment`, `PropertyValue::Text`, `PropertyType::Other`,
`Orientation::Other`, `ImageType::Other`, `ResolutionUnit::Other`, `DeclineReason::reason`,
`Occurrence::declared_bounds`, `BlockPlan::subblocks`, and the encoded text of a property block
held in the header, inside the `PropertyBlock` description. The accessors return `&str` and
`&[T]`, so most of it is invisible from outside; `PropertyValue::Text`, `PropertyType::Other`,
`Orientation::Other`, `ImageType::Other` and `ResolutionUnit::Other` are the five that a
pattern match can see.

**The reason is that a header lets one piece of text be reached many times, and the caps that
bound it do not multiply.** The reachability is most obvious in XISF, and for a long time the
rule was written as though it were XISF's alone; it is not, and the paragraph on FITS below is
what that cost. `<Reference>` resolves to a node, and § XISF decisions requires every
reference to be reported as its own occurrence — so one `<Image uid>` reached by N root-level
references is N `Header`s, one root `<Property>` or `<FITSKeyword>` reached by N in-image
references is N reported values, every root `<Metadata>` property belongs to every image, and
one root node referenced once by each of N *distinct* images is read N times over unless
something says otherwise. The multiplier is not always the reference count.
`XML element count` is 100 000 and `Attribute value length` is 1 MiB, and nothing anywhere
bounds their product: a conforming three-megabyte header can ask for a hundred gigabytes of
copies. That is invariant I5's unbounded-allocation clause on the header-only path a consumer
runs over an untrusted size-capped prefix, and it is not hypothetical — it has been found and
fixed one instance at a time eight times over.

So the rule is structural rather than per-field:

- A reported value built from header text holds `Arc<str>` (or `Arc<[T]>`). Adding a `String`
  field to `Property`, `Header`, `Occurrence`, `BlockPlan` or a `…::Other` variant reopens the
  class.
- **The rule is about text *built* per occurrence, not only about text *held* per occurrence.**
  § Fuzzing's allocation bound counts every allocation and not the peak, so a transient copy is
  as expensive as a kept one — and a "transient" copy on a branch that pushes its result is not
  transient at all. Two of the eight instances added no field to anything: an orphaned
  `CONTINUE` record rejoined its `value` and `comment` into a fresh `String` per occurrence and
  kept it, and opening a `CONTINUE` chain copied the comment attribute per occurrence for a
  continuation that mostly never came. Before writing a `to_owned()`, a `format!`, a `collect()`
  or any other allocating call inside a per-occurrence walk, ask what bounds the number of times
  that line runs. If the answer is a cap rather than the length of the input, it is this class,
  whether or not a field is involved. `read_display_function` splits five attributes into field
  vectors and holds no text at all, and it is in the cache for exactly this reason.
- **A node reached through a `Reference` is read once *per document*, and the built value is
  shared.** The memo key is the `Doc` node index — plus the `PropertyScope`, because a root
  `<Property>` reached from `<Metadata>` and again from inside an image is two different
  reported values. **The key must be document-scoped.** A memo local to a function that runs
  once per image reads a shared root node once per *image*, which is the multiplication the rule
  exists to stop with a smaller constant: N distinct images each referencing one root node at
  the `Attribute value length` cap cost 275 MB to 812 MB from a one-megabyte header, with the
  per-call memos in place and hiding it. `xisf::image::Cache` is the memo; `walk_occurrences`
  creates it and threads it through `build_occurrence`, `collect_children`,
  `metadata_properties` and `fold_records`.

  Every reader a `<Reference>` can reach must be covered by it, and the complete list is
  `fold_records` — **both** branches, the ordinary record and the orphaned `CONTINUE` —
  `read_property` from either of its two call sites, `read_cfa`, `read_resolution` and
  `read_display_function`. `build_occurrence` is the sixth, memoized by `walk_occurrences`
  itself, which is document-scoped already because the walk runs once per document. A reader
  added beside these is added to the cache in the same change.

  **A memo over records does not cover what is built from several records at once.** A
  `CONTINUE` chain's value is assembled across a run of them, so no key on one node can hold it,
  and `fold_records` runs once per *distinct* `<Image>` — `walk_occurrences`'s occurrence memo
  covers reference-reached images only. So 256 distinct images each carrying two `<Reference>`
  elements to one half-megabyte opener and one half-megabyte continuation each assembled their
  own megabyte-long `String`: 1.03 GB allocated and 264 MB held live from a 1.05 MB header,
  982× its input, with the per-record memo in place and hiding it. `close_chain` memoizes the
  assembled `Keyword` on the opening record's node and reported origin followed by each
  continuation's node in order.
- **A memo keyed on a superset of the computation's inputs is defeated by anything outside
  those inputs.** This is the general form of the mistake the entry above records, and it is
  worth more than the fix.

  The first attempt at that memo keyed the whole image's *folded list* on the whole image's
  *record sequence*. That key is exactly right for what it names: the folded list really is a
  function of the ordered records, so the memo was correct, and it hit on every fixture the
  enforcement test had. It was still no use, because the expensive object was not the list —
  it was the chain assembly, which is a function of the opener and the continuation records
  alone. Everything else in the key was free variation for an attacker: one
  `<FITSKeyword name="U00001" .../>` per image, forty bytes each, and no two images shared a
  chain that was byte-identical in both. The measured cost of those forty bytes was 11.3× the
  input becoming 982×.

  So the rule has two halves and the second is the one that gets skipped:

  - Memoize **the expensive object**, at the point it is built, not some container that
    happens to hold it.
  - Key it on **exactly what that object is a function of, and no more**. Write the inputs
    down and check them off: for an assembled chain they are the opener's text and origin and
    each continuation's text in order, so the key is those records' node indices and the
    opener's origin — a node index standing in for the text it fixes, and nothing standing in
    for anything else. A field that is in the key and not in the list is a way to miss; a
    field that is in the list and not in the key is a wrong answer. Both are silent.

  A key that is *narrower than the last one* is not the test. Narrower keys make the memo hit
  more often, which looks like progress right up to the shape that adds one more byte outside
  it. The test is whether the key and the inputs are the same set.
- **The class is not XISF's.** FITS has no `<Reference>`, and the rule was written as though
  that settled it. It does not: § FITS decisions requires an image extension to report the
  primary header's cards after its own, so the primary's list is a root list applying to every
  image exactly as root `<Metadata>` is. `FITS header cards` (4096) times `Images per source`
  (256) is a product nothing bounds, and concatenating the two lists into an owned `Vec` per
  extension held 52 MB live from a 1.07 MB input. `Header::keywords` returns a `Keywords` view
  over the two pieces for the same reason `properties()` returns one over three. And the FITS
  side has a second product beside that one — `Assembled keyword value` times `Images per
  source`, through an inherited `ROWORDER` — so one instance per format is not the end of it
  either. An argument that a multiplier does not exist is a claim about **one format**, and it
  has to be made twice.

  The cache is consulted **only for reference-reached nodes**: a direct child appears once by
  construction, so memoizing those is pure overhead. That is measured, not assumed — removing
  the gate costs the 49 000-keyword shape 8.5 MB, the 80 000-keyword image reached 256 times
  14.0 MB, and the 40 000-property one 12.9 MB.
- **A per-image list whose length is the document's is not built at all.** Sharing bounds a
  value copied per occurrence; it does nothing for a *merge*, whose contents differ per image
  even when every part of it is already shared. §11.4's root `<Metadata>` properties belong to
  every image, so an image adding one property of its own merged the whole root list into a list
  of its own: 40 000 root properties beside 256 such images allocated 3.2 GB and retained 2.2 GB
  from a 1.9 MB header, with every `Property` in it an `Arc` five times over. `Header::properties`
  returns a `Properties` view over the three pieces document order splits that merge into — the
  root properties before the image, the image's own, the root properties after it — and
  `metadata::PropertySet` carries the argument for why one split index is always enough. Before
  storing a collection built per image, ask what its length is: if the length is the input's and
  the number of them is a cap, that product is this class again and the answer is a view rather
  than a copy.
- **A value derived from a shared list is per-occurrence work even when the list is shared.**
  Making the primary's cards a `Keywords` view stops the *list* being copied; it does nothing
  for a value computed *from* it at each position. `ROWORDER` is that case — the one
  inheritable card whose text is reported rather than lexed to a number — and it multiplied the
  same way after the view was in place. Ask what a per-occurrence line derives from as well as
  what it holds.
- **A property block's encoded text and its fetched bytes are shared the same way.** An
  `inline` or `embedded` block's Base64 or Base16 text can run to the `XML header length` cap,
  and a `<Reference>` reaches its element as often as any other. The text is copied out of the
  document once per element into one `Arc<str>`, inside one `Arc` description that every
  occurrence's `PropertyBlock` shares (`Cache::property_blocks` in `src/xisf/cache.rs` holds it
  for an element with a `uid`), and a fetch decodes from that text in place rather than from a
  stripped copy. The bytes a fetch returns follow the same rule from the other side:
  `BlockBytes` is one `Arc` around the buffer the fetch produced, so a clone of a `Property`
  carrying it is a refcount, and `read_property_blocks` gives every value sharing one
  description the same `BlockBytes` from one fetch. Copying either per occurrence is this class: the text multiplies by
  references, and the bytes by values a list repeats.
- The public `Error` enum keeps its `String`s. `DeclineReason::to_error` allocates one, at the
  pixel call that actually raises it, which happens once — not once per occurrence.

One reported text is deliberately still owned, and it is not an oversight.
`Bounds::CallerSupplied::declared` is built by `Reader::current_header()` when the caller has
set `set_bounds`, so it is one allocation per call the caller made, not one per occurrence the
file declares; it is also a public field, which `Arc<str>` would change for no gain.

`RowOrder::Other` **was** the second, on the reasoning that FITS has no element reachable twice
— a card belongs to the header it was read from. That was wrong twice over. The primary
header's cards are reported by every extension, which is what the `Keywords` view is for; and
`ROWORDER` in particular is *applied* to every extension under `INHERIT = T`, so its text was
classified once per image position. The size of it is the second surprise: a `ROWORDER` value is
a **keyword** value, bounded by `Assembled keyword value` rather than by one card's eighty
bytes, because a `CONTINUE` chain assembles it. A 240 KB assembled value across 256 extensions
cost 189 MB, 64 MB of it held live, from a 1.06 MB input. `RowOrder::Other` holds `Arc<str>` and
`Decoder::primary_row_order` classifies the primary's once for the source; the `Arc` alone would
not have been enough, since `classify` allocates whatever the payload type is.

### The invariant, stated once

> **No per-occurrence allocation may be sized by a cap. It must be sized by that occurrence's
> own input bytes.**

That is the whole family in one line, and every shape above is a way of satisfying it: sharing
makes a repeated read cost a refcount, a view makes a merge cost nothing, and a document-scoped
memo makes a shared node cost one read. When a line inside a per-occurrence walk allocates, the
question is not whether the buffer is large but what number multiplies it — if that number is a
cap, the line is the defect however small the buffer is today, because a cap is what an input
gets to choose freely.

**The occurrence is not always an image, and the allocation is not always text.** Every shape
above is a header shape, and reading the rule as a rule about header text is how the same
family reaches the pixel path unchallenged. §10.6's `subblocks` is a second per-occurrence
walk with a cap of its own — `Subblock count`, 4096 — and it restarts the codec at every
boundary, so a *decoder state* built there multiplies exactly as a copied string does. Both
framed codecs were built per subblock, and zlib's input window was a flat 256 KiB whatever the
subblock held: 4096 subblocks of a 262 KB block allocated 1.25 GB from a 156 KB input, 8027×,
and the zstd half of the same shape 39.8 MB, 123×. Neither held anything live — the boundary
released each piece before building the next, so the *peak* was flat at 305 KB across the whole
range. **A flat peak is not evidence.** § Fuzzing's oracle counts every allocation rather than
the high-water mark, which is the measure this invariant is stated against.

**That walk exists twice, and one decoder is not the path.** Whether a subblocked block is
streamed or materialized depends on what else the header declares: § Streaming's floors compose
to `WholeImage` when the split is joined by byte shuffling, whose transform spans the whole
pre-split block, and equally when a checksum covers the stored block the split does not divide.
Both are combinations a writer picks for reasons of its own, so `codec::decompress` walks the
same `Subblock count` boundaries `Stream::open` does. Carrying one codec state across the
streaming walk while the materializing one built a `flate2::read::ZlibDecoder` (about 76 KB, a
`Decompress` and the 32 KiB buffer its reader wraps) or a `ruzstd::FrameDecoder` (about 9 KB)
per subblock left 4096 subblocks costing 312 MB from a 140 KB input and 37 MB from a 336 KB one.
A per-occurrence walk is identified by the cap that bounds its length, never by the decoder that
performs it.

**An uncompressed subblock is an occurrence too, and so is a decompression attempt that fails.**
Two shapes in `src/xisf/codec.rs` look like more code than they need, and each is this rule.

- **The codec state is a field of `Stream`, not of the variant saying how the current subblock is
  delivered.** §10.6.1's uncompressed subblocks sit among compressed ones as often as a file
  likes, and the obvious spelling — a `Raw` variant beside `Zlib` and `Zstd`, holding nothing —
  drops the decoder every time a raw subblock replaces it, so the next compressed one builds a
  fresh one. Alternating raw and compressed subblocks at the cap is 2048 constructions: measured,
  a zlib block split 4096 ways that way allocated 88 670 368 bytes from a 221 428-byte input,
  against the oracle's 15 474 304. `Codecs` owns the state for the whole block, both walks use
  it, and `Current` only names delivery, so a raw subblock has nothing it could drop.
- **A failed attempt is a value, not an `Error`.** Under `EqualLengthSubblocks::TryDecompress`
  a stored subblock is attempted and refused, which is not an error at all — it falls back to its
  stored bytes — and up to 4096 of them do it per block. `Error::malformed(format!(..))` on the
  refusal is an allocation per occurrence for a message nobody reads, and so is driving the codec
  through a `Read` adapter, which has to box the codec's error into an `io::Error` to say it
  failed: flate2's `Decompress` is driven directly for the resident case, and ruzstd's
  `FrameDecoder` likewise rather than through its `StreamingDecoder`. The codec's own error
  values are kept unformatted in `Fault` and spelled as an `Error` only where one is returned.
  Measured with the message and the box restored, the alternating zlib shape under the option
  grew from 306 458 bytes at 8 subblocks to 711 104 at 4096, 2.32×, and with the message alone
  1.43×; without them it is flat at 1.00×. Reaching for `?` and `map_err` on that path, which is what every other fallible call in
  the crate does, reintroduces it.

**A read is an occurrence.** `<Reference>` makes one `<Image>` as many positions as
`Images per source` allows, at twenty bytes of input each, and every position decodes the same
block again. So a working set a read builds for itself — a codec state, an input window, the
output collected from a zstd frame, a materialized block, the row buffers — is a per-occurrence
allocation whose count is a cap, however legitimate it is for the one read. Measured on a
512 × 512 `UInt16` image, a read cost 45 875 bytes on zlib, 928 459 on zstd and 528 403 on
LZ4, and 255 references to the zlib one allocated 13.1 MB from 6123 bytes. Three shapes in
`src/xisf/` follow from it, and each looks like more code than it needs.

- **`Decoder` keeps a `Spare`, and `next_image` recycles into it rather than dropping the
  read.** Every buffer in it is handed to the next read through `refit` or `Samples::refit`,
  which produce exactly the zeroed buffer a fresh allocation would, so reuse is of allocations
  and never of contents. Dropping the spare at `next_image` is the obvious simplification and
  reopens the class.
- **The spare is reused only by a read that fits in it whole, and released whole otherwise.**
  `Spare::fits` asks it of every buffer the read will size — the row buffers, a materialized
  block's stored and decompressed bytes, the zlib input window, the largest held subblock's two
  buffers — and of the codec state, which must already exist; a zstd state fits only a read of
  the same block, its window being declared by a frame header no earlier step reads. A read
  that fits releases the kinds it does not use. One that does not releases everything before it
  sizes anything. Growing one kept buffer in place while the others stay is the obvious
  shape, and it is the one that stacks reads: an earlier block's 8 MiB kept while a later one's
  4 MiB of stored bytes was sized peaked at 12.6 MB, where reading each from nothing peaks at
  8.4. Within a read, `Stream::open` keeps the same rule for a held subblock's two buffers,
  which are released together before either grows; holding the first subblock's 8 MiB output
  while the second's stored bytes were sized was the same 12.6 MB.
- **The spare stays in place until every fallible step of `begin_pixels` has passed.** A read
  that fails part-way — a corrupt stream, a refused frame header — is an occurrence too, and a
  spare moved out at the top of the function is dropped on the first `?`, so the next read
  builds the state again. `SubblockWalk::begin` hands the stream back on a failed open for the
  same reason, and `materialize` fills `spare.stored` and `spare.whole` in place and takes the
  block out only when it returns it.
- **zstd output is collected into a held buffer, not taken from `FrameDecoder::collect`.**
  `collect` builds a fresh `Vec` per call, which is a frame's worth of allocations per read;
  `collect_to_writer` drains the same bytes into `ZstdOutput::pending`.

What outlives a read is the working set it ran with, until the next read begins or the
reader is dropped. Peak memory is that of a reader keeping nothing for the same reads, plus at
most one row staging buffer and one chunk of scratch, and the excess has one source: the stored
bytes of a materialized block or a held subblock, which a reader keeping nothing releases once
they are decoded, stay allocated beside those two row buffers. Measured, it is 2048 bytes on a
1024-wide `UInt8` read and 2008 to 2048 on a 512 × 512 `UInt16` one, and nothing on a zlib,
zstd or uncompressed stream. A held-subblock read is streamed too, at `Granularity::Block`, and
carries the same excess, its subblock's stored bytes being the buffer in question. Releasing
the stored bytes after decoding would remove it and make every further read of such a block
allocate them again, which is the per-occurrence cost the spare exists to remove.
The `Reader` documentation states this to callers, and dropping the reader is how they get the
memory back. `tests/peak_memory.rs`'s `a_held_subblock_is_released_before_a_larger_one_is_sized`
and `a_kept_working_set_is_released_before_a_larger_one_is_sized` hold the two growth rules.
`tests/peak_memory.rs`'s `a_read_costs_one_read_and_not_the_occurrence_count` holds the
marginal cost of one more read of the same block under 64 bytes on every path a read can take,
and `tests/pipeline.rs`'s `a_reused_working_set_changes_no_bits` holds that a run of
differently-shaped reads produces, at every position, the bits a fresh reader produces.

### How it is enforced

`tests/header_alloc.rs` is where the rule is enforced. Its shapes assert the fuzz oracle's
bound **and** a ratio ceiling, because the bound carries a fixed 8 MiB term that hides a
multiple on any input smaller than a few megabytes: the `subblocks` instance sat at 676× its
input while passing the bound comfortably.

That file bounds the header alone — both its drivers read no pixels — so the decode path's half
of the rule is enforced beside the peak-memory shapes it belongs with, in
`tests/peak_memory.rs`. `a_subblock_costs_the_subblock_and_not_the_cap` runs for both framed
codecs and asserts the **cumulative** total rather than the peak, against the oracle's bound
and against the same block split 512 times more ways. The second assertion is the discriminating
one, for the reason the grid section below gives about one-dimensional slices: a shape at one
subblock count passes any single-point bound loose enough to hold at all, however linear in the
split the allocation behind it is.

`a_materialized_subblock_costs_the_subblock_and_not_the_cap` is the same pair of assertions on
the other decoder, its fixture shuffled so that the granularity floor is `WholeImage`, and it
asserts that floor so the fixture cannot drift back onto the streaming path and pass by
measuring a decoder the shape is not for. Two shapes for one rule, because the paragraph above
about a walk existing twice was learnt from the streaming shape passing alone.

Both run three ways over the same block: every subblock compressed, and every other subblock
uncompressed under each reading of an equal-length subblock. Each was checked by putting its
defect back. A raw subblock that drops the codec state rebuilds it 2048 times, and the oracle's
bound in the second run trips. A failed attempt that allocates is the subtler one: a formatted
message with an `io::Error` box beside it trips the third run's 2× bound, at 2.32×, but the
message alone reaches only 1.43× and passes it. So `the_attempts_cost_nothing_per_refusal` also
asserts the difference between the third run and the second, which is exact — under the option
every raw subblock is held, stored and decompressed, at the same bytes whatever the split, and a
refusal costs nothing — and allows the wide split less than one byte per subblock over the
narrow one. The message alone exceeds that by 64 bytes a refusal.

One clean shape grows with the split and is not this class: the materializing decode of the
all-compressed zlib block, 306 268 bytes at 8 subblocks and 420 336 at 4096, 1.37×. The growth is
the stored-block buffer, sized from the block's own stored bytes, which per-subblock zlib framing
makes larger as the split widens — the input grows from 936 bytes to 139 513 over the same step,
more than the allocation does, and the streaming decode of the same block, which holds no stored
block, is flat.

**A fixture that exercises the code's memo-hit shape measures the memo, not the code.** Every
reader here memoizes, and byte-identical inputs are the one shape every key hits however wrongly
it is keyed — so `image.repeat(n)` builds the fixture the defect is invisible in.
`growth_over_chain_bytes_and_distinct_images` was written that way and read 17.30, 16.30, 16.30
along its image axis, perfectly flat, while a chain memo keyed on the whole image's record
sequence sat behind it at 982× the input the moment one keyword per image differed. The seed
`xisf/shared-continue-chain-across-images` was eight copies of one image for the same reason,
which seeded the fuzzer *away* from the defect it was written for.

So: **any allocation shape built from repeated elements makes them distinct, unless the test's
subject is the sharing itself.** `tests/header_alloc.rs` has `distinct_images` and
`extension_header` for the two formats, both of which put one element nothing else carries into
every repetition; the two shapes that legitimately repeat one element are
`growth_along_root_references` and `measure_shared_image`, where N references to *one* node is
the thing being measured. The same applies to a fuzz seed: a seed the mutator has to break out
of a memo to reach is a seed pointing the wrong way.

**What a shape has to cover is a reachable *path*, not a field.** For a long time every shape
in that file was one of two: N references to one image, or one root `<Metadata>` property across
N images — and both of those are covered by memos that already existed, so the file was blind to
a root non-`Metadata` node referenced by N *distinct* images, and it exercised neither a
`CONTINUE`-named record nor a chain-opening comment. Three instances lived in that gap, and the
enforcement test passed throughout.

So a shape belongs there for every path by which one element's text can be reached a number of
times bounded by a cap. Pick the reader, pick the multiplier — N references to one image, N
distinct images referencing one root node, N references to one keyword record — and write the
product, both directions verified: the shape must fail the bound *and* the ratio before the fix
and pass both after. A new reported field that can be reached through a reference still needs a
shape, but so does a new branch, a new reader, and a new way of reaching an old one.

**A list of shapes cannot cover a class, which is why the same file also states the property.**
Appending each newly-found shape does not converge — the round after the list looked complete
found two more — so the file carries a growth property beside the list: allocation must grow no faster than the
input along every multiplier axis. Two things about how it is stated are load-bearing, and both
were learnt by the property being wrong first.

- **The figure asserted is the marginal rate, `Δalloc / Δinput`, not a growth factor from the
  first point.** A growth factor has to pay for a fixed per-document cost being amortized
  differently at each size, and a tolerance generous enough to cover that is very weak over a
  wide span: 3.0 across a 16× axis admits `n^1.4` outright. The marginal rate of an honest
  affine cost is the same at every step whatever the fixed term is, so the tolerance covers only
  the variation between one mixture of added elements and another, and it can be tight — 1.5,
  against a measured worst of 1.20.

  **The base is the cheapest step on the curve, and calling the first step the cheapest corner
  is not the same thing.** The first step is the smallest increment on the axis and so the one
  a fixed cost lands on hardest: `root references to one image` read 82.19 bytes per input byte
  at step 0 and 16.69 at step 1, which made the effective tolerance on that axis 7.4× rather
  than 1.5×. A rate that reads as zero cannot be a base either — `base * slack` is then zero
  and every honest step beside it fails — so a step that allocated less than its predecessor is
  skipped rather than saturated to zero, and an axis on which no step allocated anything is a
  failure rather than a pass.

  **A curve has to stay in one regime.** Two things break that in practice, and both were found
  by the base change surfacing them: a count past `Images per source` measures the refusal
  rather than the multiplier, and a count sampled off the phase of a doubling `Vec`'s growth
  measures the staircase rather than the slope. Powers of two inside the cap satisfy both.
- **Every axis is a grid, because every real instance is a product of two multipliers.** Pin one
  and `a * b` is perfectly linear in the other, with a flat marginal rate and nothing to see:
  four one-dimensional slices passed while two gigabyte-scale instances of exactly this form sat
  in the code. What the grid asserts is that a direction's rate *does not depend on the other
  multiplier* — the bytes allocated per extra image are the same whether the thing those images
  share is four kilobytes or four hundred — which is the invariant above stated as a
  measurement. An axis added there names both of its caps.

**The invariant covers the write report.** A description shares the reader's lists, so the
multiplier a header offers the reader it offers the plan too: 256 images pushed from one source
share one keyword list, and a rule that cannot write a keyword on that list finds it 256 times.
A `Finding` holds its item by reference count, the `Keyword` or `Property` itself with its
`Arc<str>` texts, never a `String` copy of a name, so those 256 findings hold one keyword; the
`detail` of a rule is a string literal wherever the rule's sentence allows one. A finding about
the document as a whole (`Subject::Document`, a document-scope list) is raised once, not once
per image that reaches it: the note for an array-holding primary list `push_header` left out is
one finding whatever the image count.

## A failed internal check panics in the reader and is `Io` in the writer

Both directions check invariants of their own that no input can break, and they answer a broken
one differently on purpose. The reader panics on a decoder-internal invariant: a panic there is
a defect in the crate, the frame is already lost, and the no-panic contract is about malformed
input, not about the crate's own arithmetic. The writer returns
`Error::Io(std::io::Error::other(message))` instead, from a check present in a release build and
never a `debug_assert!`: the writer owns a sink the caller may be filling over hours, a panic
there would unwind through the caller's code with a half-written file and no account of it, and
`Io` is the class whose move, abort, is already the right one. The message is fixed text formatted
from integers and enumerations only, so it carries no keyword, path or converter name
([the write design](design/2026-12-12-astroframe-write.md), § Errors → A failed internal check).

Neither is a candidate for "consistency". Turning the reader's panics into errors would invent a
recovery for a state that has none; turning the writer's errors into panics would put an unwind
where a caller holds a sink. Change neither to match the other.

## Autovectorization is fine; reductions are not

Element-wise autovectorization of `normalize_into` changes no bits. Rust emits no fast-math
flags, never contracts `a*b+c` into an FMA, and never reassociates. That does **not** extend
to floating-point *reductions* — a sum, a dot product, a horizontal add — where the compiler
reassociating would change the result. There are none on this path, and none may be added.

## What the guarantee assumes about its environment

Bit-exactness holds on targets with IEEE-754 `f32`/`f64` arithmetic and no excess precision:
every `x86_64-*`, `aarch64-*`, `wasm32-*`, and any 32-bit x86 target with SSE2 (which Rust's
`i686-*` targets enable by default). It does **not** hold on x87-only targets such as
`i586-*`, where excess intermediate precision breaks the `to_bits()` equality the contract
rests on.

It also assumes the **default floating-point environment** — round-to-nearest-even,
subnormals preserved. LLVM assumes both and Rust exposes no stable way to opt out, but a
host process that has set FTZ/DAZ in `MXCSR` breaks the guarantee from outside this crate,
which an embedding in a non-Rust host makes reachable. The crate cannot police that; the
assumption is stated rather than checked.

On `wasm32` a NaN result's payload and sign bit are nondeterministic by specification, so
the NaN half of the non-finite criterion compares with `is_nan()` there rather than
`to_bits()`.
