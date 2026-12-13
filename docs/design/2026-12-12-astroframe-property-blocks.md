# astroframe — block-valued XISF properties

Status: Approved
Design date: 2026-12-12

## Problem

An XISF property keeps its value in one of three places: a `value` attribute, the element's
character data, or a data block (§11.1). The first two are text. The data block is the only
place the specification lets a vector or a matrix live (§11.1.8, §11.1.9). It is also where
PixInsight stores an astrometric solution. A reader that reports only text values can say that
such a property exists, and nothing about what it holds.

The local corpus says how common this is. Of its 1,391 XISF frames, 419 carry block-valued
properties: 2,052 of them, up to 37 in one frame.

| Measured over the corpus | Count |
| --- | --- |
| Declared type | 1,606 `F64Vector`, 414 `F64Matrix`, 30 `String`, 2 `UI32Vector` |
| Location | 2,010 `inline:base64`, 42 `attachment`, in 3 frames; no `embedded` |
| Stored form | None compressed, none declaring `byteOrder`; 1,410 declare a checksum, spread over SHA-1, SHA-256 and SHA-512 |
| Size | Median 16 bytes; largest block 6.85 MB; largest total for one frame 21 MB |

Two consumers need those bytes. On real PixInsight output, a plate solver, or anything else
that reads the solution, has no other way to reach it. A writer that copies a frame needs them
too: it either carries these properties or reports the solution lost on every XISF to XISF copy
([the write design](2026-12-12-astroframe-write.md)).

This document specifies how the reader returns a block-valued property's value as **raw
bytes**. The bytes are the block after checksum verification, decompression and unshuffling, in
the byte order the file declares. The declared type, the dimensions and that byte order are
reported beside them. The reader does not decode the bytes into numbers. This is a reader
change the writer depends on, specified so it can be built before any writer code exists. It
ships in the same release as the writer, 0.5.0, and the version is bumped once, for that
release. It moves reported metadata and no decoded sample.

### How this document is scoped

This document amends [the library design](2026-08-18-astroframe-library.md) and follows that
document's scoping rule. The specification is cited by section and not restated, and the length here
goes to what the specification leaves open. Everything the library design settles holds unchanged
unless § Amendments to the library design document says otherwise: the error classes, the caps
mechanism, the source model, the fixture discipline and the licensing boundary. The Base64 and
Base16 decoders, the codecs and the shuffle arithmetic are the ones the pixel path already has,
written from §10 alone.

## Technical Plan

### The organizing principle, applied

"Report, don't interpret" decides the shape. The file states a type, dimensions, a byte order
and a run of bytes; the reader reports all four as stated. It swaps no byte, decodes no number,
validates no `String` block as UTF-8 and reconciles nothing. The one thing it checks is that the
block is as long as the dimensions say, because a block that fails that check has no reading at
all. A caller who wants `f64` values has everything needed to produce them, and a caller who
wants to copy the property has exactly what was stored.

### The API

```rust
// Metadata types: present in every feature configuration, as `Property` is.

#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum PropertyValue {
    Text(Arc<str>),
    Block(PropertyBlock),             // the value is a data block in the file; no bytes held
    Bytes(BlockBytes),                // a block's bytes, in memory
    Unavailable(PropertyUnavailable),
}
impl PropertyValue {
    pub fn as_str(&self) -> Option<&str>;
    pub fn as_block(&self) -> Option<&PropertyBlock>;
    pub fn as_bytes(&self) -> Option<&BlockBytes>;
}

// Each of the three: Clone, Copy, Debug, PartialEq, Eq, Hash. `ByteOrder` is also `Default`.
#[non_exhaustive] pub enum PropertyUnavailable { External, InvalidDeclared }
#[non_exhaustive] pub enum ByteOrder { #[default] Little, Big }
#[non_exhaustive]
pub enum BlockDimensions { Unspecified, Vector { length: u64 }, Matrix { rows: u64, columns: u64 } }

// Both structs: Clone, Debug, PartialEq, Eq, which `Property` and `PropertyValue` derive.
pub struct PropertyBlock { /* a shared description; no bytes */ }
impl PropertyBlock {
    pub fn dimensions(&self) -> BlockDimensions;
    pub fn byte_order(&self) -> ByteOrder;
    pub fn position(&self) -> Option<u64>;   // attachment offset; None when held in the header
}

pub struct BlockBytes { /* shared bytes */ }
impl BlockBytes {
    pub fn as_slice(&self) -> &[u8];
    pub fn dimensions(&self) -> BlockDimensions;
    pub fn byte_order(&self) -> ByteOrder;
}

// Gated exactly as `Reader` is.
impl<S: Source> Reader<S> {
    pub fn read_property_block(&mut self, block: &PropertyBlock) -> Result<BlockBytes>;
    pub fn read_property_blocks(&mut self, properties: &mut [Property]) -> Result<()>;
}
```

**Four values, and each says where the value is.**

| Value | Meaning | Produced by |
| --- | --- | --- |
| `Text` | The `value` attribute or the character data, verbatim | The reader; a caller building a property |
| `Block` | The file stores the value as a data block this crate reads. The description is here; the bytes are in the file | The reader only |
| `Bytes` | A block's bytes, with their dimensions and byte order | `read_property_block`, which returns them; `read_property_blocks`, which puts them in the caller's list; a caller building a property for the writer |
| `Unavailable` | The file declares a block this crate does not read, with the reason | The reader only |

A header never holds `Bytes`. Reading a header and holding megabytes of metadata are different
costs, and the type keeps them apart. A caller who wants the bytes asks for them, and holds them in
a value or a list of its own. The declared type stays where it is, on `Property::property_type()`. A
`value` attribute wins over a `location` on the same element.

**The description.** `byte_order()` is the `byteOrder` attribute, `Little` when absent (§10.4).
It is reported for single-byte types too, where §10.4 calls it immaterial. `dimensions()`
follows the declared type:

| Declared type | Dimensions | Item size |
| --- | --- | --- |
| A vector type (§8.4.4.5, Table 7) | `Vector { length }`, from `length` (§11.1.8) | The component width, 1 to 16 bytes, for a real type. Twice that for a complex type, 8 to 32 bytes (§8.4.4.2) |
| A matrix type (§8.4.4.6, Table 8) | `Matrix { rows, columns }` (§11.1.9). The bytes are in row order (§8.4.4.6) | As for vectors |
| `String` (§11.1.6) | `Unspecified` | None: the length is the block's |
| A scalar, complex or `TimePoint` type | `Unspecified`. §11.1.4, §11.1.5 and §11.1.7 require a `value` attribute, so the element is non-conforming. It is reported as written | None |
| `PropertyType::Other(name)` | `Vector` from `length` when the element states one, otherwise `Matrix` from `rows` and `columns` when it states both, otherwise `Unspecified`, as when it states one of the two alone. If an attribute used this way is not an unsigned integer, the value is `Unavailable(InvalidDeclared)`, as it is for a defined type | None: the name is not one the specification defines |

Two `PropertyBlock`s compare equal when they describe the same block the same way. Which reader
reported them is not part of equality, so the headers of two readers over the same bytes stay
equal.

**The fetch.** `read_property_block` takes the `PropertyBlock` a header reported and returns its
bytes. It is legal whenever the reader can be borrowed, before or after pixels are read. It
changes nothing about when `set_bounds` and `select_channel` are legal. Each call reads the
block again; the reader caches nothing. A `PropertyBlock` knows which reader reported it.
Handing it to any other reader is `InvalidRequest`, because an attachment offset from one file,
applied to another source, would return unrelated bytes under this property's name.

**The fetch, for a list.** `read_property_blocks` takes a list of properties the caller owns, such
as `header.properties().to_vec()`, and replaces each `Block` value in it with the `Bytes` that
`read_property_block` returns for its description. A `Text`, `Bytes` or `Unavailable` value is left
as it is, and so are the identifier, type, format and comment of every property. The order of the
fetches is the one a forward-only source needs: the blocks held in the header first, in list order,
then the attachments in ascending `position()`. Values that share one description, as occurrences of
one referenced element do, are fetched once and share the result. That holds within one call. A
description that two lists share, as when two images reach one element through `Reference`, is
fetched by each call whose list holds it: two fetches and two charges. On a forward-only source the
second fetch of an attachment lies behind the cursor and fails as `read_property_block` does, with
`Unsupported`, which ends that call. The first fetch that fails ends the call with its error, which
is the one `read_property_block` returns for that description, a description from another reader
included. The values replaced before it stay replaced and the others stay `Block`. A caller who goes
on past a failed block calls `read_property_block` for each. The call is the per-block fetch
repeated and has no rule of its own: each fetch is validated, charged and read as § Limits and
§ Errors state.

**Ownership and lifetimes.** `BlockBytes` owns its bytes behind a reference count and borrows
nothing from the reader. It therefore outlives the reader, and a clone of a `Property` carrying
one copies no bytes. Two `BlockBytes` are equal when their dimensions, byte order and contents
are equal. Its `Debug` output prints the length, not the contents. A `PropertyBlock` is a
reference-counted description, so an element reached through many `Reference` elements is one
description shared by every occurrence. A `PropertyBlock` stays valid for the whole life of the
reader that reported it, across `next_image()`: a root `Metadata` property belongs to every image.

**Feature gates.** The types above are metadata types and exist in every configuration, as
`Property` does. `read_property_block` and `read_property_blocks` are gated exactly as `Reader`
is. Nothing is gated on `xisf` or `checksum`: with `xisf` off no reader reports a `Block`, and a
FITS reader has no property to report. The constructors in § The writer-facing contract belong
to the `write` feature that the write design defines. No item is gated on two features:
`read_property_blocks` takes `Property` values, which every configuration has, and sets their
values itself, so a build with `read` alone has the whole fetch.

### The bytes returned

Every location form goes through one pipeline, in the order the library design fixes for
blocks: obtain the stored bytes, verify the checksum over them (§10.5, §10.6.2), decompress
(§10.6), unshuffle (§10.6.3). The result is the uncompressed block of §10.4, byte for byte.

| Location (§10.3) | Stored bytes |
| --- | --- |
| `attachment:position:size` (and the `attached:` spelling) | `size` bytes at `position` |
| `inline:base64`, `inline:hex` | The element's character data, decoded; white space ignored, Base16 lowercase |
| `embedded` | The child `Data` element's character data, decoded per its `encoding`; `compression` and `subblocks` are read from `Data` (§10.6). `checksum` is read from the `Property` element in every location form, as the pixel path reads it from `Image` (§10.5 does not move it) |

| Question | Ruling |
| --- | --- |
| Byte order | Never swapped. A `byteOrder="big"` block is returned big-endian and reported `Big` |
| Shuffling | Undone into a buffer. The item size is the compression attribute's, never the type's, as on the pixel path |
| Subblocks | Read under the reader's `EqualLengthSubblocks` setting, as pixel blocks are |
| An empty vector or matrix (§11.1.8, §11.1.9) | Zero bytes. A zero-length block in any location form yields zero bytes. §10 writes one only inline, and refusing the other forms would protect nothing |
| A `String` block | The bytes as stored. They are not validated as UTF-8 and not converted to `Text` |

### Header cost

**Constructing a reader and reading a header read no property block and decode none.** The
library design's *Header-only decode reads no pixel bytes* and *Header-only decode works on a
truncated prefix* criteria hold with "block" in place of "pixel". `tests/header_alloc.rs` keeps
its bound.

The header phase reads only what it reports: the location form, the dimensions and `byteOrder`. The
`compression`, `subblocks` and `checksum` attributes are kept as shared verbatim text, each from the
element § The bytes returned names for it, and parsed by the fetch. A block held in the header
keeps its encoded text once per element, as shared text. That is exactly what a character-data
`String` value costs. The fetch decodes the text. The header phase does not compare an attachment's
offset with the source length, and it reads no byte at that offset. Per block-valued property, the
header phase adds one small shared description, and a `Reference` to it adds nothing.

Parsing at the fetch is also what keeps a property from failing a frame. At construction, an
unknown codec or a malformed checksum on a property could surface only as a declined image, and
a property never declines an image.

### Sources

A seekable source can always supply the bytes. A sequential source follows the rule it has for
pixel blocks. An attachment ahead of the cursor is reached by read-and-discard, under the
skipped-block cap. An attachment behind the cursor is `Unsupported`, with a reason that names the
block's offset and the cursor, and says that the same file reads through a seekable source.
The description stays a `Block` either way. A header is a snapshot, and a value that depended
on the cursor would make two headers of one image disagree.

A fetch refused for any reason before its read leaves the cursor where it was. A block held in
the header is available from any source at any time. That covers 2,010 of the corpus's 2,052.

Pixel blocks and attached property blocks share one cursor. `position()` exists so a
forward-only caller can fetch attachments in ascending order, and `read_property_blocks` takes
the attachments of one list in that order. Across two lists, and between property blocks and
pixels, the order is the caller's. In the corpus, every attached
property block lies after the first image's pixel block. On a pipe, "pixels, then property
blocks" therefore reads both, and fetching the property blocks first passes the pixels. Some
callers must hold the property bytes before they stream pixels, as a plan-first copy does. Such
a caller uses a seekable source or holds the image in memory. That constraint reaches 3 of the
corpus's 1,391 frames.

### Limits

Two fields in `Limits`, each with a `with_*` setter, both tripping as `LimitExceeded`:

| Cap | Field | Default | Bounds |
| --- | --- | --- | --- |
| Property block bytes | `property_block_bytes` | 64 MiB (2²⁶) | One block: its stored size and its decoded size, each |
| Property block bytes, total | `property_blocks_total_bytes` | 256 MiB (2²⁸) | The sum over every fetch this reader admits, each charged the larger of its stored and decoded sizes |

The defaults sit about ten times above the largest block and thirteen times above the largest
per-frame total in the corpus. They are separate from the image caps on purpose. The image caps
are sized for images at 2³⁰, and a caller raising one for a drizzle output should not thereby
admit a gigabyte of metadata.

**Both sizes are known before anything is allocated.** The stored size is the attachment's
declared `size`, or the length the encoded text decodes to, computed from the text without
decoding it: from the count of its characters that are not white space, less the padding at the
end of Base64 text. Text whose count gives no whole number of bytes has no stored size and is
`Malformed` (§ Errors → Validation order, step 3). The decoded size is the compression
attribute's uncompressed size, or the stored size when there is no compression. A fetch
allocates at most three buffers (stored, decompressed, unshuffled), each no larger than its
charge. The text decode is inside that count: it writes the stored buffer from the header's
shared text and allocates nothing else, no copy of the text with its white space removed
included. One fetch therefore holds at most three times the per-block cap, and a reader's
lifetime of fetches allocates at most three times the total.

Codec state is outside that count and outside the total, which counts block buffers. The reader
keeps one decompressor per codec for its fetches, built at the first fetch that needs it and
reused by every later one, so a block reached through many references builds no state twice.
The state is separate from the pixel path's, which a streaming read owns between chunks. Its
size is bounded by the codec and not by the block: tens of kilobytes for zlib, none for LZ4, and
for zstd the window the frame declares, which `Limits::zstd_window_bytes` caps, and one zstd
block beside it, which the format holds to 128 KiB. A reader that has fetched a zstd block
keeps up to that much for its lifetime, whatever the size of the property block.

**The total is charged when a fetch is admitted, immediately before its first allocation, and
whether or not the fetch then succeeds.** A fetch refused earlier costs nothing. The total
exists because caps multiply. A header may hold 100,000 `Property` elements, each a few dozen
bytes, each pointing at the same attachment. Unless something counts, a loop that fetches every
block is bounded only by the per-block cap times the element cap. Charging on success would
leave the same loop free to allocate and fail forever. Fetching one block twice charges twice,
because it allocates twice. `read_property_blocks` charges each fetch it makes, one for each
distinct description in the list.

For a typed block the dimensions play the part geometry plays for pixels: the declared sizes
are cross-checked against them and never trusted alone. A `String` or `Other` block has no such
ceiling. Its whole bound is the per-block cap, which is why that cap is a cap of its own.
`zstd_window_bytes` and `subblock_count` apply unchanged; `materialized_bytes` and
`decoded_output_bytes` do not govern a property block.

### Errors

The fetch has no error variant of its own. It fails with the classes the library design
defines. A failed fetch concerns one property: the reader, the header and every other block
stay usable (§7).

| Class | A fetch returns it when |
| --- | --- |
| `InvalidRequest` | The `PropertyBlock` was reported by another reader |
| `Malformed` | An attribute of the stored form does not parse; an attachment starts before the end of the header region (16 plus the declared header length) or runs past a known source length; the decoded size contradicts the dimensions; the subblock sums disagree; the source ends inside the block; the text is not valid Base64 or Base16, whether its length is no whole number of bytes (step 3) or it holds a character outside the alphabet or misplaced padding (step 7); decompression does not end at exactly the decoded size |
| `Unsupported` | The codec or checksum algorithm is unknown; the block declares a checksum and the build has no `checksum` feature; the block lies behind a sequential source's cursor |
| `ChecksumMismatch` | The digest of the stored bytes differs from the declared one |
| `LimitExceeded` | Either cap trips; the subblock count or the zstd window trips its own cap; reaching the block would discard more than the skipped-block cap |
| `Io` | The source fails |

#### Validation order

Error classes depend on the order, so it is fixed, and no block buffer is allocated before
step 7.

1. The request: the description belongs to this reader.
2. The stored form: `compression`, then `subblocks`, then `checksum`. A checksum this build
   cannot verify is refused here.
3. The sizes: the attachment's placement, or for a block held in the header the length its
   text decodes to; the subblock sums; then the decoded size against dimensions × item size, in
   checked arithmetic: a product that overflows is `Malformed`. Text whose count of characters that are not white space is no whole
   number of bytes, an odd count in Base16 or one that is not a multiple of four in Base64, is
   `Malformed` here.
4. The per-block cap, on the stored size and the decoded size.
5. The source: an attachment behind a sequential cursor.
6. The total, which is charged here.
7. The read or the text decode, the checksum, the decompression, the unshuffle. A character
   outside the alphabet, or misplaced padding, is `Malformed` here.

The cross-check precedes the caps because a block that contradicts its own dimensions is malformed
at any size. Reporting the cap would send the caller to raise a limit that cannot help. Encoded text
is split between two steps on the same ground. Text with no whole number of bytes has no size for a
cap to judge, and step 3 already counts its characters, so it is `Malformed` ahead of the caps. A
character outside the alphabet is found only by decoding, which is step 7, so text that is over a
cap and holds one is `LimitExceeded`. The source check comes after everything the file alone
decides. One file therefore fails the same way through either source until the single step that
depends on the source.

#### Without the `checksum` feature

A block that declares a checksum is refused as `Unsupported` at step 2, for all three location
forms alike, before any byte is read and without moving the cursor. No unverified byte is
handed out (§10.5), and the rest of the unit stays readable (§7). A block that declares none
reads as it does in any build. On the corpus this rule decides 1,410 blocks of 2,052. That is
the measure of what a build without the feature gives up.

### What stays unavailable

Two reasons, both known from the header alone and neither one a property of the source:

| `PropertyUnavailable` | When |
| --- | --- |
| `External` | The location is `url(…)` or `path(…)`. Nothing is fetched or opened, and the address is not reported. §10.2 forbids external blocks in a monolithic unit. Following a path named by the file would also hand a file-read primitive to whoever wrote the file |
| `InvalidDeclared` | The element declares a block and the declaration cannot be read: a `location` that is not a §10.3 form; an inline encoding other than `base64` or `hex`; `embedded` with no `Data` child or no readable `encoding`; a `byteOrder` other than `little` or `big`; a vector type without a readable `length`; a matrix type without readable `rows` and `columns`; an `Other` type that states a `length` that is not readable, or that states no `length` and states both `rows` and `columns`, one of which is not readable |

So a caller sorts three cases. Two are known from the header, without attempting anything: bytes
this crate will not produce from any source (`Unavailable`, with which of the two reasons), and
bytes it produces on request (`Block`). The third is a failed request, whose error class says
whether the file, the build, a cap or the source refused. `Table` core elements (§11.3) are not
`Property` elements and stay unread, as the library design has it.

### The writer-facing contract

The writer accepts a `Property` whose value is `PropertyValue::Bytes(BlockBytes)`. The type comes
from the property. The dimensions, the byte order and the bytes come from the `BlockBytes`.
These constructors belong to the `write` feature:

```rust
impl BlockBytes {
    pub fn new(bytes: Vec<u8>, dimensions: BlockDimensions, byte_order: ByteOrder) -> BlockBytes;
}
impl Property {
    pub fn block(id: &str, property_type: PropertyType, bytes: BlockBytes) -> Property;
    pub fn with_bytes(self, bytes: BlockBytes) -> Property;   // keeps id, type, format, comment
}
```

A copy is `property.clone().with_bytes(reader.read_property_block(block)?)` for one property, and
`reader.read_property_blocks(&mut properties)?` for a list. It is done before the plan is made,
because the plan and the metadata converters that run inside it work on bytes in memory. A property
still holding a `Block` or an `Unavailable` value has no bytes to write. The writer reports it not
written.

**What "lossless copy" means.** The written property, read back, has the same identifier, the
same classified type (an `Other` name verbatim), the same `format` and `comment`, equal
`dimensions()` and `byte_order()`, and `read_property_block` returns the same bytes. The stored
form is the writer's and is not part of the claim. The location, the codec, the checksum and
the subblock split follow the write options. An alternate type spelling such as `ByteArray` is
written under its primary name.

Under every conformance setting:

| Rule | Reason |
| --- | --- |
| The writer never swaps property bytes. It writes `byteOrder="big"` when the `BlockBytes` says `Big`, on a single-byte type too. Otherwise it omits the attribute | Swapping needs the item size, which an unknown type does not have. The round trip is also defined on the bytes. §10.4 says a single-byte block should not carry the attribute; it is written there so that `byte_order()` rereads as stated. The pixel byte order in the write options does not apply |
| The type is judged as `PropertyType::classify` reads its name. An `Other` that names a type the specification defines, in either spelling, is that type | The reader classifies the written name on the way back. `Other("F64Vector")` taken at its word would be written without a `length` and reread as `InvalidDeclared` |
| The dimensions fit the type: `Vector` for a vector type, `Matrix` for a matrix type, `Unspecified` for `String`, a scalar, a complex and `TimePoint`, any kind for `Other`. For a vector or matrix type the byte length equals dimensions × item size | A block that contradicts its dimensions is `Malformed` on the way back in. A dimension the type has no attribute for does not reread. Either way the property is one nobody can read, so it is not written |
| A zero-length block is written inline and empty, whatever location the options name, in the empty inline form that the write design's § Writing XISF → Properties defines | The only zero-length form §10 defines, for an empty vector or matrix (§11.1.8, §11.1.9) |
| A caller's own opaque data is a `UI8Vector` whose `length` is the byte count | Table 7 names the type, with `ByteArray` as its alternate spelling, and §8.4.4.7 names it as the generic container for arbitrary data |

Governed by the write design's conformance setting. Strict mode does not write the property.
Lenient mode writes it as given and reports it non-conforming. The reader returns each of these
blocks as it was stored, so a same-format copy carries it:

| Block | What the specification says |
| --- | --- |
| Under an `Other` type name. The name and the dimension attributes are carried verbatim | §8.4.4 defines no such type |
| Under a scalar, complex or `TimePoint` type. It is written with no dimension attribute | §11.1.4, §11.1.5 and §11.1.7 fix the form as a `value` attribute |
| A `String` block that is not UTF-8, or holds the byte 0x00 | §8.4.4.3 |
| A zero-length `String` block | §10 allows a zero-length block for an empty vector or matrix only |

`ByteOrder` is one type for both halves of the crate: the reader reports it here and the
writer's options name the same enum.

### Fuzzing

The target `xisf_property_blocks` takes arbitrary bytes, walks every image through a
seekable and then a forward-only source, and fetches every `Block` each header reports, in
document order. Its oracle is the general allocation bound plus three times the total cap in
force, which is the allowance § Limits derives. The fuzz crate tightens both caps as it tightens
the geometry caps, so the property-block term stays small beside the header term.
`xisf_header` and the `decode_*` targets keep their bounds unchanged, which is the fuzzed form
of § Header cost.

## Alternatives

| Alternative | Why it was rejected |
| --- | --- |
| **Decode the bytes into typed vectors and matrices** | Deferred (§ Deferred and out of scope). Raw bytes cannot be decoded wrongly, are what a copy needs, and remain the only reading of an `Other` type whenever typed decoding arrives |
| **Read property blocks at construction** | A header-only sweep would read megabytes per frame, a truncated prefix would stop parsing, and a pipe would have to read past the pixels to finish a header |
| **Decode the blocks held in the header while parsing it** | Every header-only caller pays Base64, a digest and a decompression for values it never asks for. A bad digest on a property would also need to fail something at construction |
| **Keep the header bytes and re-parse on request** | The reader drops the header text after construction. Keeping it adds the whole header, up to the 8 MiB cap, to every reader's resident cost for the sake of callers who fetch |
| **Fill a `Header`'s values in place** | A header is a plain snapshot. One whose values change after the fact makes two headers of the same image unequal, and needs interior mutability in a type that has none |
| **Fetch by identifier or index** | Identifiers repeat, and lookup returns the first. An index points into one header and goes stale at `next_image()`. A description carries exactly what the fetch needs |
| **Report a passed block as `Unavailable` in the header** | The header becomes a function of the cursor. The fetch already answers, with the class the library design gives a block behind the cursor |
| **Swap to little-endian on read** | An unknown type has no item size to swap by, and a lossless copy would have to swap back. Reporting the order costs one accessor |
| **Lend the bytes from the reader's scratch, as chunks are lent** | A copier holds every block of a frame at once, before planning. Property blocks are small against the image the same caller reads |
| **One cap, per block** | `Reference` and repeated locations multiply it by the element cap (§ Limits) |
| **Reuse `materialized_bytes`** | An image cap at 2³⁰ would be the bound on metadata, and moving it for one purpose would move it for the other |
| **Keep the text decoders' white-space-stripped copy, and state the bound as four buffers** | The copy is up to twice the stored size for Base16, so a lifetime of fetches allocates about five times the total and not three. Decoding from the shared text is a smaller bound for a small change, and the pixel path sheds the same copy |
| **Report every fault in encoded text at the text decode (step 7)** | Step 3 would take an upper bound for a length that does not exist, and over-cap text with an odd digit count would be `LimitExceeded`. That sends the caller to raise a cap that cannot help |
| **Validate the whole of the encoded text at step 3** | Every text fault would precede the caps, at the price of a validating pass over text of any size before the caps admit it. The size is computed from the text without decoding it (§ Limits) |
| **Leave the fetch of a list to each caller, as a loop over `read_property_block`** | Every copier writes the same loop, and two of its rules are easy to break: only the reader that reported a description fetches it, and a forward-only source needs attachments in ascending position. `read_property_blocks` keeps both in the library |
| **A method on the writer's input that fetches from a reader** | It would be gated on `read` and `write` together, the one item gated on two features. A method on `Reader` that takes `Property` values needs `read` alone and serves a caller who writes nothing |

## Acceptance Criteria

The criteria are fixture-borne unless one names the corpus tier, and each is referenced by name.
Each fixture is built byte by byte in the test source; byte buffers are compared exactly.

1. **A block-valued property reports its description.** For a vector, a matrix, a `String`
   and a scalar type in each location form, the value is `Block` with the stated dimensions and
   byte order. An absent `byteOrder` reports `Little`. An alternate spelling (`ByteArray`,
   `Matrix`) reports as its primary. Each `Other` case of the dimensions table is graded, and a
   stated `length` that is not an unsigned integer reports `Unavailable(InvalidDeclared)`.
2. **The bytes are the block, whatever the stored form.** One payload returns the same bytes
   every time, stored as an attachment, inline Base64, inline Base16, and embedded in both
   encodings; uncompressed, under each codec, each `+sh` variant, a subblock list and an
   uncompressed subblock. A `byteOrder="big"` block returns its bytes unswapped.
3. **Empty blocks yield zero bytes.** The §11.1.8 and §11.1.9 forms, and a zero-length block in
   the other location forms.
4. **Header-only decode reads no property block.** A read-recording source shows construction,
   `current_header()` and `next_image()` touching only the header region of a unit carrying
   attached, inline and embedded property blocks. The same unit truncated after its header
   yields a complete header, and a fetch of an attached block from it is `Malformed`.
5. **Header allocation keeps its bound.** `tests/header_alloc.rs` holds three shapes for this inside
   its oracle: the smallest block-valued element repeated, one large inline block reached
   through many references, and a full `subblocks` attribute on a referenced property.
6. **A fetch is repeatable and its result is the caller's.** Two fetches return equal bytes; a
   description from image one fetches after `next_image()`; the bytes outlive the reader.
7. **The forward-only rule.** On a sequential source, an attachment ahead of the cursor
   fetches. One behind it is `Unsupported` and leaves the cursor unmoved, as the next block
   still reading shows. A header-held block fetches after everything else. For a unit whose
   property attachment follows its pixel block, pixels then property blocks read both, while
   the reverse order fails the pixels as `Unsupported`.
8. **Every fetch error has its class, in the stated order.** One fixture per cell of the error
   table, and one per adjacent pair of validation steps carrying both faults, asserting the
   earlier step's class. The checks a step orders within itself (step 2, step 3) are pairs too
   where their classes differ. Encoded text over a lowered per-block cap is graded in both
   encodings: with an odd digit count in Base16, and a count that is not a multiple of four in
   Base64, it is `Malformed`; with a whole length and a character outside the alphabet it is
   `LimitExceeded`.
9. **Checksums gate the bytes.** A wrong digest is `ChecksumMismatch` for each location form
   and each algorithm §10.5 requires of a decoder (SHA-1, SHA-256, SHA-512), and a compressed
   block with a wrong digest is never decompressed. In `tests/checksum_feature_off.rs`: a
   declared checksum is `Unsupported` in all three forms with no read recorded, the same block
   without the attribute reads, and the image decodes. There too, a block that declares a
   checksum and is over a lowered per-block cap is `Unsupported`, and a refused fetch charges
   nothing: under a total cap equal to one block's size, a block without the attribute reads
   after a block of that size was refused.
10. **Both caps trip, in both directions.** Each returns `LimitExceeded` under a lowered value
    and reads under a raised one. The total trips across repeated fetches of one block and
    across references, and counts a fetch that failed after being admitted. A block declaring a
    small stored size and a decoded size over the cap is refused with no allocation, asserted
    with the counting allocator.
11. **What is unavailable says why.** `url(…)` and `path(…)` report `External`, on a source
    that records no read beyond the header; each `InvalidDeclared` row reports that reason; in
    every case the image decodes and the other properties are reported.
12. **A description is good for its own reader only.** Handing one to a second reader over the
    same bytes is `InvalidRequest`.
13. **Fuzzing.** `xisf_property_blocks` exists, builds, holds its oracle, and replays green on
    stable with the committed seeds.
14. **A copied block is lossless.** For every fixture of *A block-valued property reports its
    description* and *The bytes are the block, whatever the stored form*, the property written by
    the writer and read back satisfies § The writer-facing contract's definition, under each
    location and codec the write options offer. The fixtures the conformance setting governs are
    graded under its lenient value; under its strict value they are not written. This one is graded
    with the writer.
15. **Corpus tier.** Over a seekable source, every block-valued property in the corpus fetches
    without error and the counts in § Problem are reproduced. Developer-invoked only, printing
    counts and sizes and no value.
16. **A list is fetched in one call.** `read_property_blocks` over a copy of a header's properties
    leaves every `Block` value as `Bytes` equal to what `read_property_block` returns for it, and
    leaves every other value and field as it was. On a sequential source, a list that names its
    attachments in descending position reads them all. Two values sharing one description cost one
    read, shown by a read-recording source, and one charge, shown under a total cap equal to the
    block's size. A failing block returns its `read_property_block` error with the values fetched
    before it replaced and the rest still `Block`; a description from another reader is
    `InvalidRequest`. An attached block that two lists share, fetched by one call for each list,
    costs two reads and two charges on a seekable source, and on a sequential source the second call
    returns `Unsupported`. The test builds with `read` and without `write`.

The library design's invariants I4 and I5 own *Header-only decode reads no property block*,
*Header allocation keeps its bound*, *Every fetch error has its class, in the stated order*,
*Both caps trip, in both directions* and *Fuzzing*, and `tests/COVERAGE.md` lists them there.

## Detailed Implementation

**Module layout.** The fetch lives with the XISF decoder and reuses its block parsers, `verify`
and `decompress` unchanged. Its one piece of codec code is the inverse shuffle, as a standalone
pass over a buffer. The pixel path keeps its fused form. The metadata types sit beside
`Property`. No format module is imported by `src/normalize.rs`, and nothing here touches it.

The text decoders (`decode_text`, `decode_hex`) lose their white-space-stripped copy. Each
decodes from the shared text into one buffer allocated at the decoded length, skipping white
space as it goes (Base64 through a fixed-size stack chunk), for the pixel path and the fetch
alike. Decoded bytes and error classes are unchanged. A length function beside each decoder
gives the decoded length from the text without allocating, for steps 3 and 4, and fails for
text with no whole number of bytes. The decoders' messages name the location form they were
given (`inline` or `embedded`).

Step 2 makes the refusal of § Without the `checksum` feature itself, on the parsed checksum.
`verify` would make it at step 7, after the caps are judged and the total is charged.

The XISF decoder keeps two values from construction for the fetch: the end of the header
region (16 plus the declared header length), for step 3, and a per-reader identity that each
description it reports carries and that `PropertyBlock` equality ignores, for step 1.
`read_property_blocks` is a loop over the same fetch and sets each value through the crate's
own access to `Property`, with no constructor of the `write` feature.

**Build order.** Four steps, each mergeable with the version unchanged: the value type, the
description and the two `Unavailable` reasons, with header cost graded; the fetch for blocks held in
the header, with both caps and every step of § Errors → Validation order such a block reaches;
the attachment fetch with the forward-only rule and `read_property_blocks`; the fuzz target. The
caps come with the first fetch because a step is merged when it ends, and no merged step leaves a
fetch that the public API reaches uncapped. The steps follow the write design's phase 0, so
`read_property_block` is written once behind the `read` gate, and `read_property_blocks` with it.
They precede the write design's phase 1, which needs the value types. The constructors of § The
writer-facing contract are built with the writer, in that phase 1. Nothing here is released before
the writer, because in this repository a version bump is the release.

**Decisions the implementer must not silently change.**

| Decision | Why |
| --- | --- |
| Checksum before decompression, and nothing returned from a block that failed either | §10.6.2; the library design's fixed pipeline order, which ends here after the unshuffle |
| The stored-form attributes are parsed by the fetch, not the header phase | § Header cost. Moving the parse earlier turns a property fault into a construction fault |
| The total is charged on admission, not on success | § Limits. Charging on success leaves failing fetches unbounded |
| `BlockBytes` wraps the buffer the pipeline produced | Copying it into another allocation is a fourth buffer the allocation bound does not allow for |
| The text decode allocates the stored buffer and nothing else | A stripped copy of the text is up to twice the stored size and is a buffer § Limits does not count |
| Text with no whole number of bytes is `Malformed` at step 3; every other text fault is found at step 7 | § Errors → Validation order. Moving either changes the class of over-cap text |
| The feature-off checksum refusal is made at step 2, not by `verify` | § Without the `checksum` feature. Left to `verify`, an over-cap block reports `LimitExceeded` and an admitted one is charged before it is refused |
| Within one call, `read_property_blocks` fetches a shared description once, and attachments in ascending position | A second fetch of one attachment lies behind a sequential cursor, and so does any attachment taken out of order |
| The reader keeps no fetched bytes | A cache makes a long-lived reader's size a function of what was asked of it, and the caller already holds the result |
| `PropertyValue::Unavailable` carries its reason | It is the `Bounds::Unavailable` shape. Changing the unit variant is a breaking change the 0.5.0 bump carries |

**Testing mechanics.** The `Unit` fixture builder has property-block helpers beside its image
ones, so the attachment-offset fixed point is solved once. Reader fixtures stay hand-built and
are never generated with the writer. The changelog entry states that no decoded sample moved,
on the evidence of the exhaustive normalization tests and the corpus differential, both
unchanged. It lists the reported-metadata changes as breaking, the shape of
`PropertyValue::Unavailable` among them (the write design's § Operations → Release).

## Deferred and out of scope

1. **Deferred** — Should vectors, matrices and block-stored strings be decoded into typed
   values? _Reason: the raw form serves both consumers and is needed regardless, as the only
   reading of a type the specification does not define. Typed decoding is an addition on top
   of it and removes nothing._
2. **Out of scope** — Should `url(…)` and `path(…)` locations be followed? _Reason: the
   library design's entry on distributed XISF, unchanged._
3. **Deferred** — Should `Header` report the pixel block's offset, so a forward-only caller can
   order pixel and property reads for any layout? _Reason: a seekable source has no ordering
   constraint, the corpus's layout is served by reading pixels first, and the constraint
   reaches 3 of its 1,391 frames._
4. **Deferred** — Should a property block be delivered in pieces? _Reason: the largest in the
   corpus is 6.85 MB beside the image it describes._
5. **Out of scope** — Should the raw bytes of other blocks (`ICCProfile`, `Thumbnail`) be
   exposed this way? _Reason: no consumer asks. A thumbnail is stepped over and an ICC profile
   is not read, as the library design has it._

## Amendments to the library design document

Recorded here; that document is edited when this one is implemented.

| Section | Current text | Amendment |
| --- | --- | --- |
| § The API, tier diagram and public type surface | Reader methods in four groups; the named public types | `read_property_block` and `read_property_blocks` join the on-demand group, noted as legal in either phase. The types of § The API here are named among the metadata types |
| § Sources: `Read` versus `Read + Seek` | A block behind a sequential cursor is `Unsupported` | The rule is stated to cover property blocks, with a pointer to § Sources here |
| § Format support matrix, "Both" row | Supported: values that are attribute-borne or character data. Declined: values stored in data blocks | Supported gains block-stored values as raw bytes. Declined reads: typed decoding of block-stored values |
| § Format support matrix, vector and matrix paragraph | A block-valued `F64Matrix` is reported with the value `Unavailable` | It is reported as `Block`, with dimensions and byte order |
| § Format support matrix, "Values arrive three ways and two are supported" | The data-block row: reported with the value `Unavailable` | All three are supported. The data-block row points here, and keeps its argument for the external forms, which report `Unavailable(External)` |
| § Format support matrix, conformance paragraph | Block-valued properties listed among declines §7.2 does not name; no inline block read anywhere | Block-valued properties leave the list. Inline blocks are read, for properties; the qualification about inline pixel data stands |
| § Errors | The `InvalidRequest` examples | Gains a description handed to another reader. § Validation order names § Errors → Validation order here as the home of the fetch order |
| § The caps | The caps table | Two rows, as in § Limits here, with the multiplication argument by pointer |
| § Fuzzing | Six targets; the oracle | The seventh target and its added term |
| *Header-only decode reads no pixel bytes* | No pixel bytes | No block bytes, pixel or property |
| *Metadata that has no FITS equivalent survives, in all its shapes* | "A block-valued property is reported with value `Unavailable` rather than dropped, carrying its type" | It is reported as `Block` with its type, dimensions and byte order, and its bytes are fetched on request |
| *Baseline XISF decoder conformance* | No test reads an inline block | Gains one, through a property |
| § Invariants, I4 | Every pixel buffer is sized from validated geometry | A property block's buffers are sized from sizes cross-checked against its dimensions and capped (§ Limits here) |
| § Decisions the implementer must not silently change | The pipeline ends at de-interleave and normalize | For a property block it ends after the unshuffle |
| § XISF decisions, the fused unshuffle | No separate unshuffled buffer exists | Scoped to the pixel path |
| § XISF decisions, checksums | Embedded contents are verified at construction | True of embedded image blocks. A property block in any location form is verified by its fetch |
| § XISF decisions, "Declined" means two things | A block-valued `String` property is skipped rather than fatal | The clause is removed; such a property is reported as `Block` |
| § Local corpus validation | The decode sweep | The sweep fetches every property block (the corpus-tier criterion here) |
| § Deferred and out of scope, entry 6 | Should the API expose raw, undecoded block bytes below the native-sample layer? | Narrowed to pixel blocks, where its reason holds. A property block has no native-sample layer above it, so its raw bytes are the only form |
| § Deferred and out of scope, entry 12 | Should block-valued properties be decoded? | Becomes the typed-decoding question of entry 1 here; reading them is settled |

`docs/intentional-patterns.md` extends its entry on shared header text to the encoded text of a
header-held block and to `BlockBytes`. The crate documentation, `README.md` and `CHANGELOG.md`
change with the implementation and are not edited by this design.
