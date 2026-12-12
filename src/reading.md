# Three tiers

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

# Streaming is real, and the API says how real before you decode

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

# Hardening

Malformed input produces an `Err`, never a panic, a hang, or unbounded allocation. Every
size the header declares is a cross-check rather than an allocation size, and [`Limits`]
bounds the geometry that is not. The crate sets `#![forbid(unsafe_code)]`.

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
