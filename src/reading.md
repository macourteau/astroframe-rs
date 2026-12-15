# Reading

A [`Reader`] walks the image positions of a FITS file or an XISF unit, reports each header
before a pixel is read, and decodes the pixels on request, natively or normalized.

## Three tiers

```no_run
use astroframe::Reader;

# fn main() -> astroframe::Result<()> {
let mut reader = Reader::open("frame.fits")?;
while reader.next_image()? {
    let header = reader.current_header()?;
    if header.decline_reason().is_some() {
        continue; // a position this version will not decode
    }
    let image = reader.read_image()?;
    println!("{}x{}", image.width(), image.height());
}
# Ok(()) }
```

Tier 1 is the header alone — constructing a `Reader` reads no pixel byte. Tier 2 decodes a
whole image into a destination. Tier 3 is chunked delivery, and tier 2 is implemented on
top of it, which makes "streamed and whole-buffer decode produce bit-identical buffers"
true by construction rather than by two code paths agreeing — and a tier-3 caller reaches
the same guarantee by handing [`Reader::normalizer`] to [`Chunk::normalize_into`].

## Streaming is real, and the API says how real before you decode

[`Header::granularity`] reports **how much of the input the decoder must hold before it
can produce any sample** — not how large a chunk you receive, and not where in the
destination those samples land. Conflating any of the three is the easy mistake.

| Source | Granularity | Peak memory above the destination buffer |
| --- | --- | --- |
| FITS, any `BITPIX` | `Rows` | one I/O buffer (kilobytes) |
| XISF, uncompressed, no checksum | `Rows` | one I/O buffer |
| XISF, `zlib` or `zstd`, no shuffling, no checksum | `Rows` | I/O buffer + the codec's window |
| XISF, `lz4`/`lz4hc` **+ `subblocks`**, no shuffling, no checksum | `Block` | one subblock, compressed and decompressed |
| XISF, `zlib`/`zstd` **+ `subblocks`** holding a subblock of equal lengths, read under [`EqualLengthSubblocks::TryDecompress`] | `Block` | one subblock, compressed and decompressed |
| XISF, `zlib` **+ `subblocks`**, no shuffling, no checksum | `Rows` | zlib's floor is already `Rows`; `subblocks` cannot lower it |
| XISF, `subblocks` **+ shuffling** | `WholeImage` | the shuffle spans the whole pre-split block |
| XISF, `subblocks` **+ checksum** | `WholeImage` | the digest covers the whole stored block |
| XISF, `embedded` | `WholeImage` | the pixels were materialized during the header parse |
| XISF, one `lz4`/`lz4hc` or checksummed block covering the image | `WholeImage` | the stored block plus its decompressed form |

Each property of a block imposes a **floor**, and the granularity is the **worst** of
them, not the first one found. A `Block` floor is promoted to `WholeImage` unless the
block is split into subblocks; a `Rows` floor is never promoted. An uncompressed subblock —
XISF Revision 2's name for a pair whose two lengths are equal — is read straight from the
source and imposes no floor of its own.

What that is worth, honestly: tier 1 is the big win and applies to every format and codec
— a metadata sweep over a night's frames stops being a decode at all. FITS tier 2 is worth
roughly half of peak. Real integrated masters are uncompressed and unchecksummed, so XISF
streams by rows exactly as FITS does. For a compressed single-block frame streaming wins
nothing, and the API says so before you decode.

## Block-valued properties

An XISF property can keep its value in a data block rather than as text, and that is where a
vector, a matrix or PixInsight's astrometric solution lives. The header reports such a value
as [`PropertyValue::Block`]: a [`PropertyBlock`] giving the declared dimensions and byte order,
with the declared type on [`Property::property_type`], and no byte of the block. Reading the
header reads none of it.

The bytes are a fetch away, legal before the pixel phase and during it.
[`Reader::read_property_block`] returns one block as [`BlockBytes`], and
[`Reader::read_property_blocks`] replaces every `Block` value of a list the caller owns with the
[`PropertyValue::Bytes`] it fetches:

```no_run
use astroframe::{PropertyValue, Reader};

# fn main() -> astroframe::Result<()> {
let mut reader = Reader::open("master.xisf")?;
if reader.next_image()? {
    let header = reader.current_header()?;
    let mut properties: Vec<_> = header.properties().iter().cloned().collect();
    reader.read_property_blocks(&mut properties)?;
    for property in &properties {
        if let PropertyValue::Bytes(bytes) = property.value() {
            println!("{}: {} bytes", property.id(), bytes.as_slice().len());
        }
    }
}
# Ok(()) }
```

The bytes are the block as the file stores it, after the checksum, decompression and
unshuffling it declares: no byte is swapped and no number is decoded, so turning them into
`f64`s by the reported byte order is the caller's step. A block held in the header (`inline` or
`embedded`) fetches from any source at any time; an attached one behind a sequential source's
cursor is [`Error::Unsupported`], as any block behind it is. A block this crate does not read,
such as one in an external file, is [`PropertyValue::Unavailable`] with the reason.

## Hardening

Malformed input produces an `Err`, never a panic, a hang, or unbounded allocation. Every
size the header declares is a cross-check rather than an allocation size, and [`Limits`]
bounds the geometry that is not. Two of its caps govern property blocks alone:
[`Limits::property_block_bytes`] bounds one block's stored and decoded sizes, and
[`Limits::property_blocks_total_bytes`] bounds the sum of every fetch a reader admits, a fetch
that then fails included. The crate sets `#![forbid(unsafe_code)]`.

A reader takes its caps inside [`DecodeOptions`], whose finishers stand in for the
[`Reader`] constructors:

```no_run
use astroframe::{DecodeOptions, Limits};

# fn main() -> astroframe::Result<()> {
let untrusted = Limits::default().with_total_samples(64 << 20);
let mut reader = DecodeOptions::from(untrusted).open("upload.fits")?;
# let _ = reader.next_image()?;
# Ok(()) }
```
