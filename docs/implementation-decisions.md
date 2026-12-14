# astroframe — implementation decisions

Companion to [`design/2026-08-18-astroframe-library.md`](design/2026-08-18-astroframe-library.md),
the specification. This file does not supersede it.

It records what the design document deliberately does not: the resolutions of the choices that
document leaves to the implementer. A reviewer grading the code against the design should read
this first, so a resolved choice is not mistaken for an unresolved one.

## The four choices the design left unmade

### 1. `PropertyScope::Root` — dropped

The variant does not exist. `PropertyScope` is `Image | Metadata`.

The design doc's `properties()` rule (§ Format support matrix → *Scope is reported*) yields
exactly three kinds of entry for a selected image: that image's own child properties, root-level
`Metadata`-scope properties, and root-level properties reaching it through a `Reference` — and
that last kind is "tagged with the scope of the element it is attached *to*, not the root".
An unreferenced root-level property is not reported at all. So no path produces `Root`, and a
variant no path produces is a claim the type cannot keep.

XISF §11.4 does have three scopes; that is a fact about the format rather than about what this
crate reports, and the design doc's sentence naming three of them is describing the format.
`PropertyScope` is `#[non_exhaustive]` under the crate-wide rule in § The API, so adding `Root`
later — if a rule ever produces it — is an addition rather than a break.

### 2. `CallerSupplied { declared }` — stays `Option<String>`

The asymmetry here is real, and is forced by the design rather than chosen here.
§ The API requires `declared` to report "the file's own text verbatim whenever it declared a
`bounds` at all, **usable or not**, and `None` only when it declared none". A numeric pair
cannot represent an unparseable declaration, which is precisely the case the field exists to
preserve, so the type is `Option<String>` and its siblings stay numeric. Documented on the
field rather than smoothed over.

### 3. `chunks()` — infallible

`Reader::chunks()` returns `Chunks`, not `Result<Chunks>`. Constructing the cursor commits the
reader to the pixel phase (§ The API → *Phases, and what resets*) but reads nothing; every
error the pixel phase raises — the total-samples cap, the declared-size cross-check, the byte
caps, I/O — surfaces from `next_chunk()`, which already returns `Result`. One error path per
stream rather than two.

This changes no observable class or ordering: the pixel-phase order § Errors → Validation order
fixes is evaluated on the first `next_chunk()`, and a caller that calls `chunks()` and then
`next_chunk()` sees the same error it would have seen from a fallible constructor.

### 4. `Malformed` versus `Unsupported` for enum values — doc placement, no code choice

The rule itself is stated twice and consistently: § XISF decisions gives the criterion ("unknown
values of the enumerations decoding *depends on* — `sampleFormat`, `pixelStorage`, `colorSpace`
— are hard errors; unknown values of `imageType`, `orientation` and a `Resolution`'s `unit`
degrade to unknown and are reported as text") and § Deliberate divergences from prior art gives the class ("malformed enumerations are
`Malformed`, declined-but-valid features are `Unsupported`"). § Errors is the doc's named home
for classes and carries neither.

Nothing about the implementation is undecided, so this is recorded as a documentation finding
rather than a code choice. The implementation follows the two statements
above: an unrecognized `sampleFormat`/`pixelStorage`/`colorSpace` spelling is `Malformed`; a
recognized one this version declines (`Complex32`, `Complex64`, `CIELab`) is `Unsupported`.

## Decisions the design left to the implementer

The design's Detailed Implementation section is explicit that "choices not named here are the
implementer's". These are the ones a reviewer is most likely to want the reasoning for.

### Geometry accessors are `u32`

`Header::width`, `height` and `channels` return `Option<u32>`. § The API's rule over all four
geometry facts is that `Header` reports `None` "for any geometry or sample-format fact whose
declared value has no representable form in this crate's model", and it names "a field beyond
the representable width" among the XISF cases. `u32` is that width.

The alternative, `u64`, buys nothing a caller can use: the `Total samples` cap is 2³⁰ by
default, so any axis a decode reaches is far inside `u32`, and `select_channel(k)` and
`Image::channel(k)` both want a narrow index. A FITS `NAXISn` above `u32::MAX` reports no
geometry and declines the position as `Unsupported` — a valid, self-consistent file using an
axis length this version does not represent, which is what `Unsupported` means.

### The identity `DisplayFunction`'s literal values are reconstructed, not quoted

§11.9 gives the identity display function only as Equation [9], and the converted local copy
of the specification strips every equation to an empty image reference — so the literal
parameter values cannot be read from `reference/xisf-1.0-spec.md` at all.

`DisplayFunction::default()` uses midtones 0.5, shadows 0.0, highlights 1.0, low range 0.0,
high range 1.0 in every channel. That is the midtones transfer function's ordinary identity,
and it is what §11.9's surrounding prose states when it says a midtones balance of 0.5 defines
a linear function. Nothing in this crate applies a display function to a sample, so the values
are reported metadata rather than arithmetic; the reconstruction is recorded here so it is not
mistaken for a quotation.

### `properties()` and `keywords()` return views, not slices

`Header::properties()` returns `Properties<'_>` — a borrowed view over the root `<Metadata>`
list, the image's own properties and the single index the two interleave at — rather than
`&[Property]`. `Properties` and `PropertyIter` are exported beside `Property`.

`Header::keywords()` returns `Keywords<'_>` on the same grounds, over the image's own cards and
the list it inherits.

The design doc fixes the *report* (§ Format support matrix → *Scope is reported*, § The API)
and never fixes the return type, and the report is unchanged: the same properties, in the same
document order, each tagged with the same scope. What changes is that the merged list is never
materialized. §11.4's root properties apply to every image, so materializing it costs one copy
of the whole root list per image that adds a property of its own — 3.2 GB allocated and 2.2 GB
retained from a 1.9 MB header, at 40 000 root properties and 256 images, every count inside its
cap. That is invariant I5's unbounded-allocation clause, and no amount of sharing inside
`Property` reaches it, because what multiplies is the merge and not the text.

The view is sound because node indices are assigned in document order and a subtree is a
contiguous run of them, so an image's own properties — the ones reported at positions inside
that image — never fall *among* the root list, only between two of its entries.
`metadata::PropertySet` states the argument in full, including the nested-image case where the
two elements are not siblings.

`Properties` reads like a slice: `len`, `is_empty`, `get`, `iter`, `Index<usize>`,
`IntoIterator` and a `Debug` that prints the one merged list.

`Keywords<'_>` is the same shape over two pieces and no split index, and it exists because the
reasoning that once exempted `keywords()` was **XISF-only and false for FITS**. The exemption
read: a root-level `FITSKeyword` reaches an image only through a `Reference`, which is one of
that image's own entries, so no root list applies to every image. That holds for XISF and says
nothing about the other format. § FITS decisions mandates the opposite there — *"Both headers'
cards are always reported … the extension's followed by the primary's"* — which makes the
primary header exactly a root list applying to every image, with `FITS header cards` (4096) as
its size and `Images per source` (256) as its multiplier. Concatenating the two into an owned
`Vec` per extension allocated 53 MB and held 52 MB live from a 1.07 MB input, at 4090 `HISTORY`
cards and 256 zero-width `IMAGE` extensions.

### `RowOrder::Other` holds `Arc<str>`

`RowOrder::Other(Arc<str>)`, matching `Orientation::Other` and `ImageType::Other`, and the
`Decoder` classifies the primary header's `ROWORDER` once for the source rather than at each
image position. Both halves are needed: `classify` allocates whatever the payload type is, so
sharing the payload without sharing the classification changes nothing.

`ROWORDER` is the one card `INHERIT` gates whose **text** is reported — the other three are
lexed to numbers — so under `INHERIT = T` the primary's value is applied to every extension. Its
length is bounded by `Assembled keyword value` rather than by a card's eighty bytes, a
`CONTINUE` chain assembling it, so `Assembled keyword value` times `Images per source` is
another unbounded product: a 240 KB assembled value across 256 extensions cost 189 MB, 64 MB of
it held live, from a 1.06 MB input.

The report is unchanged — same classification, same text, `classify` keeps its signature and
still takes `&str` — and a caller matching `RowOrder::Other(text)` gets an `Arc<str>` that
derefs to `&str` where a `String` did.

The general lesson is the one `docs/intentional-patterns.md` states as the rule both the shapes
and `tests/header_alloc.rs` serve: an argument that a multiplier does not exist has to be made
per format, and this file is where it is recorded when it is.

### FITS reports `PixelStorage::Planar`

`Header::pixel_storage()` reports `Some(PixelStorage::Planar)` for FITS. § The API's rule that
"an accessor whose format does not define the concept returns `None` rather than a fabricated
value" names `orientation()` on a FITS frame and `scaling()` on an XISF one; pixel storage is
not one of those. FITS 4.0 defines the data array's ordering, so a `NAXIS = 3` cube *is* stored
plane by plane — that is a structural fact of the format rather than an attribute this crate
invented, and reporting it saves every caller a format special-case. `color_space()` is the
opposite and reports `None` for FITS, which genuinely declares no colour space.

### `Samples` derives `PartialEq`, and the bit discipline is enforced in the tests

`Samples` derives `PartialEq`, so `==` on `Samples::F32` compares eight `f32` values the way
Rust compares floats: `0.0 == -0.0` is true and `NaN == NaN` is false. That is the opposite of
this crate's own comparison rule, which is `f32::to_bits()` precisely because a sign-of-zero
difference is a real difference in a decoded frame.

The derive stays anyway, and the rule is enforced where it is violated — in the tests. Two
reasons, and the second decides it:

1. A public container of floats whose `==` means bitwise identity is surprising in a way the
   type system cannot warn about. It would report `NaN == NaN` as true, which no Rust reader
   expects from a type that is not `Eq`, and it would make two buffers a caller considers equal
   compare unequal. Removing the derive instead trades that surprise for a missing impl on a
   public type, which is a breaking API change for every downstream `assert_eq!`.
2. `to_bits()` comparison is a **test** discipline: it exists so an endpoint test cannot pass
   while the decoder moves a bit. Callers are free to compare decoded samples however their
   application means to. Enforcing it through the public API's `==` puts the rule in the wrong
   place, and — because the decoded bits are part of this crate's API surface — changes what a
   released version does for an input that already worked.

So the discipline is mechanical rather than remembered: `tests/common/mod.rs::assert_same_bits`
is the one copy every suite grades with, and the `greps` job in `.github/workflows/ci.yml`
fails the build on an `assert_eq!` over a float sample buffer anywhere under `tests/`.

### A card's value carries its kind, and a structural keyword is read only from its own kind

`Keyword` carries a `ValueKind` — `CharacterString`, `Other`, `Commentary` — beside the three
texts, and every structural keyword this crate lexes is read through a lookup that refuses a
character-string spelling. `SIMPLE = 'T'` does not assert conformance, `BITPIX = '16'` is not
the integer 16, and `NAXIS1 = '512'` sizes nothing. Each lands on the row its keyword already
has in § Errors' decline table: `SIMPLE` not being a logical value is `Malformed` at
construction, and `BITPIX`, `NAXIS`, a `NAXISn`, `PCOUNT` or `GCOUNT` not being an integer
value is `Malformed` at a declined position. The card is still **reported** verbatim — the
value text is what the file wrote, and `Keyword::value_kind()` is what says it was written in
quotes.

FITS 4.0 §4.2 gives every keyword a value *type*, so this is the standard's own distinction
rather than a strictness this crate invented. The keywords whose declared type **is** a
character string — `XTENSION`, `ROWORDER` — read from the quoted spelling as before; the rule
is the keyword's type, not a preference for unquoted text. Nothing in FITS makes the two forms
interchangeable, and reading a string as the value of a numeric keyword is the silent plausible
repair § The organizing principle refuses everywhere else.

**Leniency here protects nothing real.** The choice was measured before it was made: 302 FITS
files across two corpora — ESO, MAST (HST, JWST, TESS), IRSA, SDSS, SkyView, PixInsight,
amateur capture software, and all 120 `fpack` variants — carry 28 444 cards with quoted values
between them, and **not one** of them quotes `SIMPLE`, `BITPIX`, `NAXIS`, a `NAXISn`, `PCOUNT`,
`GCOUNT`, `GROUPS`, `EXTEND`, `BLANK`, `ZIMAGE` or `TFIELDS`.

The kind is a copyable enum rather than text, which is the `Arc<str>` discipline in
`docs/intentional-patterns.md` applied to a field that is not text at all: a `String` naming
the kind would be one allocation per card, and a header may carry 4096 cards across 256 image
positions. It rides in the padding `Arc<str>`, `usize`, `Option<usize>` and `KeywordOrigin`
leave, so `size_of::<Keyword>()` is 48 bytes with it and was 48 bytes without;
`metadata::keyword_layout::keyword_stays_packed` holds that.

`ValueKind` is public and `#[non_exhaustive]`, under the crate-wide rule in § The API. It
distinguishes only what the parse distinguishes: §4.2.1's character string is separated from
everything else because unquoting is where the fact would otherwise be lost, while §4.2.2's
logical through §4.2.6's complex floating are a parse of the reported text and are reported as
`Other` together. `Commentary` is the keyword with no value field at all, which is a third
state rather than an empty value — a `COMMENT` card and a card carrying an empty value field
are different cards. The next entry says which keywords those are.

The kind is also what chooses a keyword's serialization on write
([the write design](design/2026-12-12-astroframe-write.md), § Writing FITS → Card rendering):
`CharacterString` is quoted, each embedded quote doubled; `Other` is written as its text, as
given and never reformatted, the verbatim rule read backwards; and `Commentary` takes the
commentary layout, the name in bytes 1 to 8 and the text after it with no value indicator. So a
keyword rereads as the tuple it was written from, kind included.

### Commentary is the same keyword in both containers

Three reporting rules, and each reports `ValueKind::Commentary` with an empty value and the
text as the comment:

- A FITS record named `COMMENT`, `HISTORY` or blank is commentary whatever follows the name,
  `= ` in bytes 9 and 10 included. Its text is bytes 9 to 80 trimmed at the end, so
  `COMMENT = 'x' / y` reports the text `= 'x' / y`.
- An XISF `COMMENT` or `HISTORY` keyword with an empty value is commentary. Its text is the
  `comment` attribute, and the empty text when the element has none.
- An XISF keyword with an empty `name` and an empty `value` is commentary by the same rule. It
  is the form a blank-named FITS record takes there.

An empty value is one test for all three names: the `value` attribute is absent, empty, or
ASCII blanks only. `value="''"` is the null string, which FITS 4.0 §4.2.1.1 keeps apart from an
absent value, and it stays a valued keyword under these names as under every other.

The reason is the one behind every rule about keywords here: a keyword means the same thing
whichever container it came from. FITS 4.0 §4.4.2.4 gives the three names to commentary and
gives such a record no value, so a card parser that asks about the value indicator before the
name reports a value the standard says is not there. On the XISF side, reporting the same
keywords as valued keywords with nothing in the value would give one thing two kinds. For
commentary to cross from one format to the other, the two must agree on what a commentary
keyword is.

One predicate, `keyword_text::is_commentary_name`, names the three names for both decoders.
`tests/commentary.rs` holds one hand-built fixture per rule and asserts the whole reported
tuple. An assembled `CONTINUE` string is not part of this: it is not trimmed where its chain
ends, and the same file pins that in each format.

### The five sizing keywords are read once per HDU, and the reasons stay separate

`fits::hdu::Sizing` holds `BITPIX`, `NAXIS`, the `NAXISn` run, `PCOUNT` and `GCOUNT` as the
cards wrote them, lexed once per HDU and carried on the `Hdu`. It holds **data, never a
verdict**: a value that did not read is `None`, a negative one is a negative `i64`, and the
`NAXISn` run is truncated at the first axis that did not read, that truncation point being the
fault expressed as a length. `is_image_position`, `first_fault` and `data_unit_size` each
consume it and assign their own class, in their own order, in their own words.

That split is the design's, not a convenience: § Errors → Validation order requires the decline
table to stay independent of the size formula, so that a header carrying two faults classifies
determinately. Sharing the *lexing* is what removes the drift; sharing the *judgement* would
remove the rule.

**The `999` bound on `NAXIS` goes away rather than moving.** § Errors enumerates the unsizable
reasons exhaustively — a missing, unparseable or out-of-standard-set `BITPIX`; a missing or
unparseable `NAXIS`, `NAXISn`, `PCOUNT` or `GCOUNT`; a value of one of them with no reading as
a size; or arithmetic that overflows the `u64` the computation runs in — and a parseable,
in-range-for-`i64` `NAXIS = 1000` is not among them. It needs no bound of its own either:
`NAXIS1000` is not a name an eight-byte keyword field can hold, so the axis run reaches a
`NAXISn` that is not there and returns the enumerated fault. What stays is a check that `NAXIS`
is not **negative**, which is not scope but arithmetic — the axis run over a negative `NAXIS` is
empty, so without it the unit would size as though the header declared no axes at all. Scope
belongs to `first_fault`, which already declines `NAXIS = 1` and `NAXIS > 3` as `Unsupported`.

Reading the run once has one observable consequence, and it is the two functions agreeing
rather than one of them changing its mind: a **random-groups primary missing `NAXIS1`** is
unsizable, where the size formula previously stepped over it by starting the axis product at
`NAXIS2` and never asking whether `NAXIS1` was there. `first_fault` called that same header
`Malformed` on the missing `NAXIS1` throughout, so the walk was sizing a header the decline
table had already refused. §6.1.1 makes `NAXIS1` mandatory and fixes it at 0, so a conforming
random-groups header is unaffected.

### A source begins where its `Reader` is built

§ Sources has XISF locate attached blocks "by absolute file offset" and does not say where the
file begins when the cursor a caller hands over is not at the stream's first byte — a frame that
is one member of a larger buffer, or a source the caller has read a prefix of. Both source modes
answer the same way: the source begins at that cursor. Every position the file declares — an
XISF attachment, a FITS data unit and its rows — is measured from there, and so is the length
the geometry cross-check compares against. A frame mid-stream decodes exactly as it would alone,
error text included (`pipeline::a_frame_mid_stream_decodes_the_same_bits_in_every_source_mode`,
`pipeline::a_truncated_frame_mid_stream_fails_as_it_does_at_offset_zero`).

Measuring from the stream's first byte instead is not a neutral alternative. A unit's attachment
positions are offsets within the unit, so resolved against the stream they land in whatever
precedes it, and those bytes decode as pixels with `Ok` — past the header-region rule, which
compares positions the file declares, and past the length cross-check, which would be lenient
by exactly the bytes in front. Refusing a cursor that is not at 0 would lock out the container
case a sequential source has always handled.

### The equal-length reading is an enum on `DecodeOptions`, named after the specification

§ XISF decisions fixes what Revision 2's §10.6.1 requires and that the attempt it permits is
opt-in; the shape of the knob is left open. It is `DecodeOptions::equal_length_subblocks`, of
type `EqualLengthSubblocks { Uncompressed, TryDecompress }`, `#[non_exhaustive]`, `Copy`, `Eq`,
`Hash`, `Default` (`Uncompressed`) and `Debug`, set through `with_equal_length_subblocks`.

An enum rather than a `bool`, because `with_equal_length_subblocks(TryDecompress)` reads at the
call site where `with_try_decompress(true)` reads as a mode switch with no subject, and because a
third reading — refusing such a subblock, say — is an addition to a `#[non_exhaustive]` enum and
a break to a `bool`. `Uncompressed` is §10.6.1's own term for what the default makes of the
subblock; `TryDecompress` is what the option does, in the order it does it. A field of
`DecodeOptions` rather than of `Limits`, because a cap decides only whether a file is refused
and this decides which bytes a block decodes to (§ The API). FITS has no subblocks and ignores
it, and the type exists in every feature configuration so that `DecodeOptions` is one type
whichever formats are built.

The writer keeps to the default reading from its side: it never emits a compressed subblock of
exactly its uncompressed length. An encoder output that is not shorter than its input is the raw
fallback, so a subblock stored at its own length is always its raw bytes, and a reader under
either value of `EqualLengthSubblocks` decodes it to the same pixels.

### What counts as the codec refusing an attempt

§10.6.1's attempt succeeds if "the decompression succeeds and generates exactly *u*_i bytes";
otherwise the subblock is read as stored. "Succeeds" is resolved to the end-of-stream test every
compressed subblock is already held to: the codec yields exactly `u` bytes and then has nothing
further to give. Every way that test fails is a refusal and falls back — an LZ4 block that does
not decode or decodes to another length, a zlib stream the inflater rejects or that ends short of
or runs past `u`, a zstd frame whose header or blocks do not decode. Bytes after the end of a
zlib stream, or of a complete zstd frame, are ignored, as they are for every compressed subblock
of those codecs on every route — a `zstd_raw` frame of 256 bytes with eight bytes of filler
after it decodes — so they do not make an attempt fail either. A bare LZ4 block has no end
marker to stop at, and refuses the same filler. One failure is not a refusal: a zstd frame header declaring a window above
`zstd_window_bytes` is a cap the attempt tripped on what may be a valid stream, and it is
reported as `LimitExceeded`.

Two consequences follow and are accepted. A *stored* subblock whose bytes happen to be a valid
stream of the codec yielding exactly `u` bytes is read as compressed under the option — the
false positive the specification's wording admits, negligible for pixel data behind a zlib
header check or a zstd magic, and never reached under the default. And a damaged compressed
subblock of equal lengths falls back silently, which is the carve-out § XISF decisions
records.

### An empty pair is never attempted

`(0, 0)` is an uncompressed subblock under both readings. There is nothing to attempt: no codec
yields zero bytes from zero bytes in a way that could differ from copying them, and building or
resetting a codec state to learn that would be per-pair work a list of 4096 empty pairs
multiplies. It also keeps an empty pair out of the granularity decision, so it never moves a
framed block off `Rows`.

### One held pair moves the whole block's floor

Granularity is reported per block, so a `zlib` or `zstd` block whose list holds a single
non-empty equal-length pair reports `Block` under `TryDecompress`, although its other pairs still
stream incrementally between the held one's boundaries. A per-pair floor would describe the
decode more finely and is not something `Granularity` can say; `Block` is the honest worst case
of the block, which is what the floors compose to everywhere else.

### A held subblock's stored bytes are read for no codec

The stored bytes of a subblock held whole — a bare LZ4 subblock, or one attempted under the
option — are read from the source before any codec sees them, so a source failing there is
`Io`, as it is for an uncompressed block's rows, and never a codec's complaint about bytes it
did not get.

### The chunk order of `Normal` storage is a contract

For XISF `Normal` storage with several channels, chunks arrive row-major across channels: each
channel's part of row 0 in channel order, then each channel's part of row 1. A chunk never
spans rows. The transposition produces that order because it stages one input row and every
input row holds samples for all channels, so the order could be read as an accident of the
implementation. It is a contract instead. A consumer that puts rows back together as they
arrive holds one row and no more, and only because no part of row `r + 1` is delivered before
every channel's part of row `r`. A decoder that delivered a channel at a time would still
satisfy the chunk contract of § Streaming and would make that consumer hold the image.

`pipeline::normal_storage_delivers_chunks_row_major_across_channels` asserts the order on each
route a `Normal` block takes: read directly, through a codec that streams by rows, and through
one decoded whole.

### An external location is `External` whatever else the element declares

A block-valued property is checked in one order: the location form, then `byteOrder`, then the
dimensions its type needs. The first fault decides, and the two reasons only differ at the first
step: a `url(…)` or `path(…)` location reports `PropertyUnavailable::External` even when the
same element also carries an unreadable `byteOrder` or `length`. Nothing about such a block can
be read from any source, and the reason a caller can act on is that it lives outside the file.

### One description per element, memoized on `uid`

Every occurrence of a block-valued `<Property>` reports the same `PropertyBlock`, including the
two reports of a root property reached both from `<Metadata>` and from an image, which the
property memo keys apart by scope. The block memo is therefore keyed on the node alone. It is
gated on the element carrying a `uid` rather than on how the occurrence reached it, because only
an element with a `uid` can be reached twice, and that keeps the map off the element-heavy
shapes the other memos' gate protects.

### `BlockBytes` is one pointer

`BlockBytes` holds its dimensions, byte order and bytes behind one `Arc`. Every reported
`Property` carries a `PropertyValue`, which is as wide as its widest variant, so three inline
fields would widen every property by 16 bytes whether or not it holds bytes; one pointer keeps
`PropertyValue` at 24 bytes, which `metadata::property_blocks::a_value_stays_as_narrow_as_its_text`
pins.

### The dimensions cross-check is checked, not saturating

A vector or matrix block's decoded size must equal its dimensions times its item size. The
product is computed with checked `u64` arithmetic, and an overflow matches no declared size.
Saturating arithmetic would make dimensions whose product overflows equal to a declared
uncompressed size of `u64::MAX`, which is a match where the rule wants a contradiction.

### A property block's stored form is judged as a pixel block's, with one check fewer

A `subblocks` attribute on a block with no `compression` is `Malformed` at the stored-form step,
the pixel path's rule. The pixel path's other stored-form check, an `item-size` larger than the
block, is not made for a property block: such a block has no complete item, §10.6.3 stores a
trailing partial item unaltered, and the unshuffle returns the bytes as stored. A zero-length
shuffled block is the case that makes the difference visible.

### The fetches keep their own codec state, one per codec

A reader keeps a codec state for its property-block fetches, built on the first fetch that
decompresses with that codec and reused by every later fetch, through `read_property_block`
and `read_property_blocks` alike. A fetch is an occurrence: a block reached through many
`<Reference>` elements is fetched once per occurrence, twenty bytes of input apiece, and the
total cap charges a one-byte block one byte, so it admits all of them. Built per fetch, the
state was a per-occurrence allocation sized by a cap, 180 MB for zlib and 42 MB for zstd from
82 KB of header. The state is not fetched bytes, so the reader still keeps no block, and both
codecs reset it at the start of every pair, so no fetch's result depends on the one before it.

It is not the pixel path's state. That one lives in the decoder's working set, which a
streaming read holds mid-stream between chunks, and whose reuse rule decides what a read may
keep by the block it read last; a fetch in between would reset a decompressor under a read and
make that rule a function of which properties a caller asked for. And both codecs' states are
kept, unlike the pixel path's, which releases the other codec's: references alternating
between a zlib and a zstd block would otherwise build a state at every step. What a reader
keeps after its fetches is therefore about 43 KB for zlib, nothing for LZ4, and for zstd the
window the frame declares, which `zstd_window_bytes` caps, with one zstd block beside it. The
format caps a block at the smaller of the window and 128 KiB (`Block_Maximum_Size`), and the
decoder holds one beside the window it retains in order to decode it. Neither is charged
against the total, which counts block buffers.

That bound holds because a fetch pulls a zstd block 16 KiB at a time. `ruzstd`'s decode
buffer holds whatever one pull asks for beside the window and never shrinks, so a block decoded
in one pull leaves the decoder a buffer the block's size, which a kept decoder then keeps for
the reader's lifetime. Measured with a declared 128 KiB window, a fetched 4 MiB block left
4,465,997 bytes held where a 256 KiB block left 271,694. Pulled in pieces, both leave 271,694:
the 128 KiB window, one 128 KiB block and the decoder's tables. `tests/property_block_alloc.rs`
fetches both sizes and asserts that what the reader keeps is the same for each. Only the
fetches' state pulls in pieces (`Codecs::pieced`). The pixel path's states ask for the whole
destination in one pull.

### The Base64 decoder works in chunks of 1024 characters

The text decoders read from the header's text in place, skipping white space as they go, and the
Base64 one hands the engine 1024 characters at a time from a stack array. Every chunk is whole
quads, so every byte decodes as it would from the whole text. The engine accepts padding only at
the end of what it is given, so a chunk that is not the last is refused if it holds any: decoded
whole, the text would have been refused there. The length a text decodes to is counted in bytes
of the text, so a character outside ASCII counts by its UTF-8 length; such a character is outside
the alphabet and the decode refuses it in any case.

### The skipped-block cap is judged with the source, at step 5

On a sequential source, an attachment further ahead of the cursor than `skipped_block_bytes`
allows discarding is `LimitExceeded` at step 5, beside the refusal of one behind the cursor, and
not when the read moves the cursor at step 7. Both are what this source can reach, decided
without reading, and both come after everything the file alone decides. Judged at step 7, the
refusal would come after the total is charged, so a block the source could never deliver would
spend the total of every fetch after it. The check is the one the sequential source's `seek_to`
makes before it reads, called without moving the cursor, so the pixel path and the fetch refuse
the same positions with the same messages.

### `read_property_blocks` shares a description by identity

Within one call, values are fetched once when they carry the same description: the one
reference-counted description every occurrence of a referenced element shares, compared by
address. Two elements that describe the same block the same way are two descriptions and two
fetches, as they are through `read_property_block`. Equality would merge them, and since
equality ignores which reader reported a description, it would also let another reader's
description be served from this reader's bytes instead of refused as `InvalidRequest`. The
order, blocks held in the header and then attachments by ascending position, is a stable sort,
so held blocks keep list order and attachments at one position keep theirs.

### The corpus tier counts stored forms from the header text

The *Corpus tier* criterion reproduces counts the reader does not report: how many blocks are
inline or attached, compressed, declaring `byteOrder` or declaring a checksum. Those attributes
are the fetch's to parse, and no accessor exposes them, so
`corpus::every_property_block_fetches_and_the_counts_hold` reads them from each header's text
with a small scanner of its own rather than from the reader's `Debug` output, which is not API.
The same scan counts each frame's block-valued elements, and the test fails when the reader
reports a different number, which is what makes "every block-valued property fetches" a claim
about the file rather than about what the reader chose to report. A `Metadata`-scope property
belongs to every image, so it is counted and fetched at the first image only. The counts are
asserted against the property-blocks design's § Problem figures. Its sizes, "6.85 MB" and
"21 MB", name no unit, so a measurement agrees when it rounds to the figure in decimal megabytes
or in mebibytes. A failure prints a frame's path, a property's index and an error's class, and
never an identifier, a value or an error message, which can quote the header.

### The zero bytes of an XISF gap are written from no buffer of their size, except the reservation

`residency` names no term for the zero bytes the alignment puts after the header and between
blocks, up to 65,534 each. The writer therefore allocates none: a fill or gap goes through the
run buffer when the writer has one, and is otherwise handed to the sink from a static block of
zeros. The one allocation that holds a gap is the zero-filled header reservation of a unit whose
header is written last on a seekable sink, which the hardening rules require to be one fallible
allocation and which reaches the first block. `residency` counts it there, at its longest, one
byte fewer than the alignment. The 16-byte preamble is allocated with every XISF header, so it
is counted with `H` on every XISF unit.

### An embedded unit keeps its stored blocks until its header is rendered

§ Streaming and memory gives an embedded unit the `Sequential` column "with every block also in
`H` as text", and its peak-memory row grades a 1 MP Base64 image at 2.6 `S`: the block once, as
stored, beside its text, with the usual margin. The writer holds exactly that. Every embedded
block, plain ones included, is stored through the held unit's subblock path and kept as segments
to `finish`, where the header is rendered once into one fallibly reserved buffer, each block's
text encoded straight from its segments, and handed to the sink in one write. `residency`
therefore counts `ΣS` for every embedded unit, as it does for a held compressed or digested one.
Rendering a plain block's text as its samples arrive would save `S`, but would fix the header
before the stored bytes exist and give the plain case a path of its own.

## Dependency policy: one reviewed exception

§ Dependencies of the design assumes the runtime graph is clean of the banned numeric helpers.
It is not, by exactly one entry: `typenum` matches `powi`.

```
typenum/src/int.rs:  fn powi(self, _: Z0) -> Self::Output {
```

It is type-level *integer* exponentiation on `Z0`/`PInt`/`NInt`, evaluated by the compiler. No
`f32` or `f64` appears in the crate and it computes nothing at runtime, so it is not on a decode
path. `typenum` reaches the graph through `digest` → `crypto-common` → `hybrid-array`, which is
to say only with the `checksum` feature.

This is the design's own rule working as written: a hit anywhere is a release blocker pending
review of whether that code sits on a decode path. That review is recorded here rather than in a
commit message, and the lint lane fails if `typenum` ever leaves the graph, so the exception
cannot rot into a silent hole.

The writer's encoders come from the crates the reader already decodes with: `lz4_flex` under
its `safe-encode` feature, and `flate2` on the same `miniz_oxide` backend. The scan reads each
vendored crate whole, encoder halves included, and finds nothing in either. A hit there, in
`safe-encode` or in the encoder half of any codec crate, is reviewed and recorded in this same
form, an entry here and a name in the allow list; none is expected.

## What real frames found that no fixture did

The corpus sweep is the only check that exercises the **streaming** path on real data, and that
path did not work. Every `zlib` and `zstd` block with no checksum — the one combination that
streams — stalled indefinitely; a single `next_chunk()` call never returned. Committed fixtures
did not catch it because they are small enough to fit the priming buffer, so the failure needed a
large frame to appear at all.

Three distinct defects, each found only after fixing the one in front of it:

1. **A codec handed a zero-length read concludes the stream ended.** `flate2` turns it into
   `MZFlush::Finish` and thereafter dribbles bytes; the symptom is not an error but a decode
   that crawls. Reacting to the empty read is too late. The source is read *directly* by the
   codec through a reader that borrows it for the call, so zero means end of block and nothing
   else. No buffer threshold can substitute: measured, `ruzstd` consumed a full mebibyte inside
   one call and then asked for 23 KiB more.
2. **Input exhausted is not output exhausted.** A decompressor holding bytes it could not emit
   because the destination was full must be flushed, not declared truncated.
3. **`ruzstd` retains `window_size` bytes while a frame is unfinished.** Bailing out when the
   stored block is spent strands the tail of every image whose last bytes sit in that window —
   which is why only the small-sample zstd variants failed at first, their images being small
   relative to a 2 MiB window.

Measured on a large `Float32` frame, the same bytes both ways: the streamed `zlib` path went
from never completing to one chunk per row in 408 ms, while the materialized path was unchanged
at 427 ms. The *shape* matters as much as the total — streaming reaches its first five chunks in
352 µs against 356 ms, because it does not inflate the whole block first. That difference is
what `Rows` granularity is for, and it was worth nothing while the path did not terminate.
