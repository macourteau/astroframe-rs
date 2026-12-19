# astroframe

[![crates.io](https://img.shields.io/crates/v/astroframe.svg)](https://crates.io/crates/astroframe) [![docs.rs](https://img.shields.io/docsrs/astroframe?label=docs.rs)](https://docs.rs/astroframe) [![CI](https://img.shields.io/github/actions/workflow/status/macourteau/astroframe-rs/ci.yml?branch=main&label=CI)](https://github.com/macourteau/astroframe-rs/actions/workflows/ci.yml) ![MSRV](https://img.shields.io/crates/msrv/astroframe.svg)

A Rust library that reads and writes **FITS** and **XISF** astronomical image frames.

To convert frames from the command line, or see what they hold, see
[`cli/`](https://github.com/macourteau/astroframe-rs/tree/main/cli), which holds the
`astroframe` command.

Reading a frame gives you its header metadata (geometry, exposure, gain, pixel scale, pointing,
timestamps) and its pixels. The pixels come either in the file's own sample type or normalized
to `f32` in `[0,1]`, row-major and channel-planar.

Writing takes native samples and a description of each image, and produces FITS image HDUs or a
monolithic XISF unit on any `std::io::Write` sink. Before the first byte is written, the library
tells you whether the file will reread as described.

```toml
[dependencies]
astroframe = "0.5"
```

Its default feature set is pure Rust end to end: no C library, no `-sys` crate, and no
build-time toolchain beyond `cargo`. The one exception is the `libzstd` feature, off by default,
which compiles libzstd from C to write zstd. The crate itself sets `#![forbid(unsafe_code)]`.

## What it supports

**Deferred** means not supported, but left open for a later version. **No** means not supported,
with nothing planned. An image the reader does not support is reported with a reason, and the
other images in the file can still be read (see [Declined images](#declined-images)).

### Files and images

| | Read | Write |
| --- | --- | --- |
| FITS primary HDU and `IMAGE` extensions, `NAXIS` 2 or 3 | Yes | Yes |
| XISF 1.0 monolithic units | Yes | Yes |
| Several images in one file, either format | Yes | Yes |
| Gray and RGB images (in FITS, three planes with nothing marking them as RGB) | Yes | Yes |
| XISF planar and `Normal` (interleaved) pixel storage | Yes | Yes |
| XISF little-endian and big-endian blocks | Yes | Yes |
| FITS tile-compressed images (`fpack`) | Deferred | Deferred |
| XISF `colorSpace="CIELab"` | Deferred | Deferred |
| FITS tables (`TABLE`, `BINTABLE`) | No, stepped over | No |
| FITS random groups | No | No |
| FITS `NAXIS = 1`, `NAXIS > 3`, or a zero-length axis | No | No |
| XISF distributed units and external data blocks | No | No |

### Sample formats

| Sample format | FITS | XISF |
| --- | --- | --- |
| `U8` | Read and write, `BITPIX = 8` | Read and write, `UInt8` |
| `U16`, `U32`, `U64` | Write, as `BITPIX` 16, 32, 64 with the standard unsigned `BZERO`; read back as `I16`, `I32`, `I64` | Read and write, `UInt16`, `UInt32`, `UInt64` |
| `I16`, `I32`, `I64` | Read and write, `BITPIX` 16, 32, 64 | Write only, as the unsigned type, and only with the standard unsigned `BZERO` |
| `F32`, `F64` | Read and write, `BITPIX` -32, -64 | Read and write, `Float32`, `Float64`; writing needs `bounds` by default |
| `Complex32`, `Complex64` | Not in the format | No |

XISF defines no signed sample format, and FITS stores unsigned integers as signed ones with an
offset. [FITS integers and the unsigned convention](#fits-integers-and-the-unsigned-convention)
explains what you get back and when it can be normalized. XISF has no `BSCALE` or `BZERO`, so a
plan to write a FITS image with any other scaling to XISF is refused.

### XISF compression and checksums

| | Read | Write |
| --- | --- | --- |
| `zlib` | Yes | Yes |
| `lz4` | Yes | Yes |
| `lz4hc` | Yes | Deferred |
| `zstd` | Yes | With the `libzstd` feature |
| Byte shuffling (`+sh`), with any codec | Yes | Yes |
| Subblocks, with any codec | Yes | Yes |
| `sha-1`, `sha-256`, `sha-512`, `sha3-256`, `sha3-512` checksums | Yes, verified | Yes |

### XISF block locations

| | Read | Write |
| --- | --- | --- |
| Attached to the file | Yes | Yes |
| `embedded`, in Base64 or hex | Yes | Yes |
| `inline`, on a `<Property>` | Yes | Yes |
| `inline`, on an `<Image>` (§11.5 forbids it) | No | No |

### Metadata

| | Read | Write |
| --- | --- | --- |
| FITS keywords, with long strings (`CONTINUE`) and long names (`HIERARCH`) | Yes | Yes |
| XISF `FITSKeyword` elements | Yes | Yes |
| XISF properties with text or scalar values, as text | Yes | Yes |
| XISF vectors, matrices and strings stored in data blocks, as raw bytes | Yes | Yes |
| XISF vectors and matrices as typed numbers | Deferred | Deferred |
| XISF `ColorFilterArray`, `Resolution`, `DisplayFunction` | Yes | Yes |
| XISF elements shared through `Reference` | Yes | Deferred; written once per image instead |
| FITS `CHECKSUM` and `DATASUM` | Reported; verification deferred | On request |
| FITS `INHERIT` | For `BSCALE`, `BZERO` and `ROWORDER` | `INHERIT = T` on extensions, under `Conformance::Lenient` only, and only where it would not change what a reread reports |
| XISF `Thumbnail` | Deferred | Deferred |
| XISF `ICCProfile`, `RGBWorkingSpace` | No | Deferred |
| XISF XML signatures | Ignored; the unit still reads | No |

The library does no image processing: no debayering, calibration or stretching, and no
interpretation of WCS keywords.

## Reading pixels

The same code reads both formats:

```rust
use astroframe::Reader;

fn average(path: &str) -> astroframe::Result<()> {
    let mut reader = Reader::open(path)?;
    while reader.next_image()? {
        if let Some(decline) = reader.current_header()?.decline_reason() {
            println!("declined: {decline}");
            continue;
        }

        // Normalized `f32` in `[0,1]`, one channel's plane after another.
        let image = reader.read_image()?;
        let sum: f64 = image.samples().iter().map(|&s| f64::from(s)).sum();
        println!("{} x {}, mean {}", image.width(), image.height(), sum / image.samples().len() as f64);
    }
    Ok(())
}
```

Normalizing needs a range, and some files do not state one: FITS floating-point images never do.
`read_image` returns `Unsupported` for those. Supply a range with `set_bounds`, or use
`read_samples` to get the file's own samples, which works for every image the crate reads.

## Reading a header without decoding a pixel

Constructing a `Reader` and reading a header reads no pixel byte, so a metadata sweep over a
night's frames never pays for a decode.

```rust
use astroframe::{Bounds, Reader};

fn survey(path: &str) -> astroframe::Result<()> {
    let mut reader = Reader::open(path)?;

    // A file holds one or more image *positions*: FITS calls them HDUs, XISF calls them
    // <Image> elements. `next_image` walks both and returns false at the end.
    while reader.next_image()? {
        // Past a successful advance a header always exists, so this is a `Result` rather
        // than an `Option`.
        let header = reader.current_header()?;

        // A position this version will not decode says so, in a class and a sentence, rather
        // than by erroring — and the rest of the file still walks.
        if let Some(decline) = header.decline_reason() {
            println!("declined: {decline}");
            continue;
        }

        // The three axes move as a unit, so they are read as one value.
        if let Some(g) = header.geometry() {
            println!("{} x {} x {}", g.width, g.height, g.channels);
        }

        // Where the normalization range came from is reported, never guessed at.
        match header.bounds() {
            Bounds::Declared(r) => println!("bounds {}..{} (declared by the file)", r.lo(), r.hi()),
            Bounds::FormatDefault(r) => println!("bounds {}..{} (format default)", r.lo(), r.hi()),
            other => println!("bounds {other:?}"),
        }
    }

    Ok(())
}
```

## Writing a frame

A write has three steps:

1. Describe the output as a `Document` of `ImageSpec`s. This commits nothing.
2. Call `WriteOptions::plan` to get a `WritePlan`, which fixes the encoding and says what a
   reread would lose.
3. Open the plan as a `Writer`, which puts bytes in the sink.

Planning never fails and reads no sample, so a tool copying a night's frames can plan each one
first, skip those that would lose something, and show the plan's report as the message.

```rust
use astroframe::{Document, Format, ImageSpec, Keyword, SampleFormat, SampleSlice, WriteOptions};

fn write_pattern() -> astroframe::Result<()> {
    let mut image = ImageSpec::new(4, 2, 1, SampleFormat::U16)?;
    image.keywords_mut().push(Keyword::string("OBJECT", "a test pattern"));
    let document = Document::from(image);
    let samples: Vec<u16> = (0..8).map(|i| i * 8000).collect();

    // FITS has no unsigned 16-bit type: the plan stores the image as `BITPIX = 16` under
    // `BZERO = 32768` (FITS Table 11), which rereads as the samples supplied.
    let plan = WriteOptions::new(Format::Fits).plan(&document);
    if !plan.is_lossless() {
        // Every loss is a finding, with its effect, its cause and what it applies to.
        println!("{}", plan.report());
        return Ok(());
    }
    let mut writer = plan.sequential(Vec::new())?;
    writer.write_image(SampleSlice::U16(&samples))?;
    let (file, report) = writer.finish()?;
    println!("{} bytes, lossless {}", file.len(), report.is_lossless());
    Ok(())
}
```

The writer writes what you state: no sample is converted unless you attach a converter, and
keyword and property text is written as given.

`Conformance::Strict`, the default, writes conforming FITS Standard 4.0 or XISF 1.0. It leaves
out any item the specification does not allow, and reports a finding for it.
`Conformance::Lenient` writes such an item as stated when this crate's reader reads it back, and
reports it as non-conforming.

`WritePlan::residency` says how much the writer will hold on a given sink before anything is
allocated; the crate documentation has the table.

## More examples

[`examples/`](examples/) has a program for each of these:

- Reading: header-only reads, whole-image decode, native samples, metadata, streaming, untrusted
  input and multi-channel bounds.
- Writing: one image to both formats, the losslessness query, a streamed copy, converters,
  several images in one file, the XISF codecs and the sample hooks.

## Block-valued XISF properties

An XISF property can keep its value in a data block instead of as text. Vectors and matrices are
stored that way, and so is PixInsight's astrometric solution. The header reports such a value as
`PropertyValue::Block`, which carries the declared type, dimensions and byte order but none of
the bytes, so a header sweep still reads no block. You can fetch the bytes before or during the
pixel phase:

```rust
use astroframe::{PropertyValue, Reader};

fn solution(path: &str) -> astroframe::Result<()> {
    let mut reader = Reader::open(path)?;
    if reader.next_image()? {
        let header = reader.current_header()?;

        // One block: `read_property_block` returns its bytes as `BlockBytes`.
        for property in header.properties() {
            if let Some(block) = property.value().as_block() {
                let bytes = reader.read_property_block(block)?;
                let len = bytes.as_slice().len();
                println!("{}: {:?}, {len} bytes", property.id(), bytes.dimensions());
            }
        }

        // A whole list: every `Block` value becomes `Bytes`, the rest is left as it was.
        let mut properties: Vec<_> = header.properties().iter().cloned().collect();
        reader.read_property_blocks(&mut properties)?;
        let fetched = properties
            .iter()
            .filter(|p| matches!(p.value(), PropertyValue::Bytes(_)))
            .count();
        println!("{fetched} block-valued properties fetched");
    }
    Ok(())
}
```

You get the block after the checksum, decompression and unshuffling the file declares. No byte is
swapped and no number is decoded: use the reported type and byte order to do that yourself.

Two caps in `Limits` apply to these fetches and to nothing else. `property_block_bytes` (64 MiB)
bounds one block's stored and decoded sizes, and `property_blocks_total_bytes` (256 MiB) bounds
the sum of everything one reader fetches. A block this crate does not read, such as one in an
external file, is reported as `PropertyValue::Unavailable` with the reason, and nothing is
opened.

## From C and C++

[`ffi/`](https://github.com/macourteau/astroframe-rs/tree/main/ffi) holds a C interface and a
C++17 wrapper over the whole API, reading and writing, built from source with cargo and CMake.
It is unstable: any version may change it.

## Features

| Feature | Default | What it adds |
| --- | --- | --- |
| `read` | yes | The reading API: `Reader` and its options, sources and chunks |
| `write` | yes | The writing API: `Document`, `WriteOptions`, `WritePlan`, `Writer` and the converters |
| `fits` | yes | The FITS decoder and encoder, for whichever directions are on |
| `xisf` | yes | The XISF decoder and encoder, and with them `quick-xml`, `lz4_flex`, `flate2`, `ruzstd` and `base64` |
| `checksum` | yes | XISF block checksums, verified on read and computed on write (`sha1`, `sha2`, `sha3`) |
| `libzstd` | no | The zstd encoder of the XISF writer: libzstd through `zstd`, `zstd-safe` and `zstd-sys`, compiled from C. Reading zstd needs none of it |

Turning off `read` or `write` removes that direction's public items. Turning off a format removes
none; it is answered at run time, when every reader constructor returns `Unsupported` for that
format and every plan to write it is refused for the build.

The **empty** feature set is supported: the crate still compiles and still exposes the header
types and the normalization primitive. `checksum` without `xisf` is inert.

## Minimum supported Rust version

**1.88.** This is the version the crate turns out to need, not a target it is held to, and CI
checks that the declared number stays true. Raising it is a minor bump at `0.x`.

## How it behaves

### Report, don't interpret

`astroframe` reports what the file says. The only transformation it applies is the
sample-to-`[0,1]` normalization that the format specifications define. A
`ROWORDER = 'BOTTOM-UP'` frame is reported as bottom-up and delivered in stored order. An XISF
`orientation` is reported and applied to nothing; `PEDESTAL` and XISF `offset` are reported and
subtracted from nothing. Those choices belong to your code.

The same rule means the crate never guesses. A frame it cannot decode under its documented rules
is an error.

### Declined images

A **decline** is not an error. When this version does not read a position in the file, it
reports a class and a reason, and the walk continues. The class is `Unsupported` where the file
is valid and uses something out of scope, and `Malformed` where the file contradicts the format:

| Declined | Class |
| --- | --- |
| FITS tile-compressed images (`ZIMAGE = T` on a `BINTABLE`) and random groups (`GROUPS = T`) | `Unsupported` |
| FITS `NAXIS = 1`, `NAXIS > 3`, and any zero-length axis | `Unsupported` |
| XISF `Complex32`, `Complex64` and `colorSpace="CIELab"` | `Unsupported` |
| Any other XISF codec or checksum algorithm name | `Unsupported` |
| An XISF image block in an external file, which §10.2 forbids in a monolithic unit | `Malformed` |
| `inline` on an XISF `<Image>`, which §11.5 forbids | `Malformed` |

FITS `TABLE` and `BINTABLE` extensions carrying no `ZIMAGE` are stepped over, so they are not
declined positions. Neither is a `NAXIS = 0` primary, the ordinary shape of a multi-extension
file: the walk advances past it to the extensions. A `BITPIX` outside the six the standard
defines is `Malformed`, and the message names the set.

### Normalization is pinned bit-for-bit

Every container shares one normalization primitive, so the two formats cannot drift apart. It is
deliberately **not** the idiomatic `x as f32 / 65535.0`: the two forms disagree by one ULP on
0.78% of 16-bit levels. **The decoded bits are part of the public API**, so switching between
them would be a breaking change. Read
[`docs/intentional-patterns.md`](https://github.com/macourteau/astroframe-rs/blob/main/docs/intentional-patterns.md)
before touching it.

### FITS integers and the unsigned convention

`Header::sample_format` reports the **storage** type the container declares, and native samples
come back in exactly that type. In FITS, `BITPIX` alone decides it. A frame using the unsigned
convention reports the signed type it is stored in (`BITPIX = 16` is `I16` whether `BZERO` is
32768 or 0), and its native samples are the stored signed integers, unshifted. There is no `I8`,
because no source can produce one.

The convention shows up in two other places. `Header::scaling` reports `BSCALE` and `BZERO`
verbatim, and `Header::bounds` supplies a format default only where the physical values provably
occupy `[0, 2ⁿ − 1]`. Normalization then applies `BSCALE × raw + BZERO` before the range map, so
a stored `-32768` reaches `0.0` and `32767` reaches `1.0`.

| `BITPIX` | `BSCALE`, `BZERO` | `Header::bounds` | Normalized output |
| --- | --- | --- | --- |
| `8` | `1`, `0` | `FormatDefault(0, 255)` | yes |
| `16` | `1`, `32768` | `FormatDefault(0, 65535)` | yes |
| `32` | `1`, `2147483648` | `FormatDefault(0, 2³² − 1)` | yes |
| `64` | `1`, `2⁶³` | `FormatDefault(0, 2⁶⁴)` | yes |
| any integer `BITPIX` | any other `BSCALE`, `BZERO` pairing | `Unavailable(NoFormatDefault)` | only through `set_bounds` |
| `-32`, `-64` | any | `Unavailable(NoFormatDefault)` | only through `set_bounds` |

At 64 bits the reported `hi` is `2⁶⁴`, not the literal `2ⁿ − 1`. `Bounds` carries `f64`
endpoints, and `2⁶⁴` is the nearest `f64` to `2⁶⁴ − 1`. The same holds for XISF `UInt64`. This
does not affect the normalized output, because both endpoints are powers of two:
`k = 1.0f32 / ((hi − lo) as f32)` is exactly `2⁻⁶⁴`, and `2⁶⁴ − 1` still normalizes to exactly
`1.0`.

Any other pairing is refused. A genuinely signed frame would have half its levels saturate to
black, and a rescaled frame would normalize to a sliver near zero; both would still look like
images. FITS defines no representable range for floats either. `DATAMIN` and `DATAMAX` are
reported as ordinary keywords and not used as a range, because they describe the range the data
occupies, not the range it is displayed against.

In XISF, an integer image takes §8.5.5's `[0, 2ⁿ − 1]` default. §11.5.1 makes `bounds` mandatory
on a floating-point image, so one without it has no normalized output.

### XISF subblocks

Subblocks are read as §10.6.1 of XISF 1.0 Revision 2 defines them:

- A pair whose compressed and uncompressed lengths are equal is an *uncompressed subblock*,
  copied as stored.
- Every other pair, including one longer than its data, is decompressed to exactly its declared
  length, or the block is `Malformed`.
- A block without `subblocks` is one such pair.

Files written before Revision 2 by an encoder that compressed every subblock can hold a
compressed subblock of equal lengths, which the default reads as stored bytes.
`EqualLengthSubblocks::TryDecompress`, set through `DecodeOptions::with_equal_length_subblocks`,
tries to decompress such a subblock first, as §10.6.1 permits. It is off by default because it is
a repair: a damaged subblock of that shape decodes to its stored bytes without an error unless
the block declares a checksum.

### XISF checksums

The `checksum` feature is on by default because §10.5 requires SHA-1, SHA-256 and SHA-512 of
every decoder; under §7.2, a build without the feature is not a baseline XISF decoder. The three
algorithms that Table 9 gives two spellings for (`sha-1` and `sha1`, for example) are read under
both.

A block that declares a checksum is verified before anything decompresses it. With the feature
off, such a block declines its own position, and the rest of the unit stays accessible as §7
requires.

### Streaming granularity

`Header::granularity` reports **how much of the input the decoder must hold before it can
produce any sample**, per position and before a pixel is read. Each property of a block imposes
a floor and the granularity is the worst of them, so `subblocks` lowers nothing once shuffling
or a checksum spans the whole block. The unshuffle itself is computed per byte on the way out,
without materializing an unshuffled copy of the block.
[The crate documentation](https://docs.rs/astroframe) has the row-by-row table.

### Versioning

A release that changes one decoded bit for an input it already decoded is breaking.

For written output the contract is what a file decodes to and what the plan says, never the
bytes. A release that changes what a reread reports for some document and options, or a plan's
verdict, is breaking. One that changes only the bytes written (an encoder upgrade, a default
level, element order, the version string the XISF header carries) is not.

[CHANGELOG.md](https://github.com/macourteau/astroframe-rs/blob/main/CHANGELOG.md) records what
each release did to the decoded bits and to written output.

## How it is validated

There are two kinds of evidence for what the reader supports:

- **CI**: fixtures built byte by byte in the test source, which run on every push.
- **corpus**: `#[ignore]`d tests over a collection of frames kept outside the repository and
  reached through `ASTROFRAME_CORPUS`. CI never depends on the corpus, and you do not need it to
  build or test the crate.

Everything the reader supports or declines is covered by both, with these exceptions:

| Covered by | What |
| --- | --- |
| corpus only | XISF `UInt32`, `UInt64` and `Float64` images |
| CI only | Declines other than tile-compressed FITS, and the stepping over of FITS tables |
| CI only | `sha3-256` and `sha3-512` checksums |
| CI only | Uncompressed subblocks, and a block stored at exactly its uncompressed size without `subblocks` |
| CI only | `embedded` blocks in hex, and the block locations of a `<Property>` |

All six FITS sample types are compared sample for sample against an independent FITS decoder on
each push. The reported granularity and the peak memory it promises are also graded on each push,
for every row of the table in the crate documentation.

Written files are graded on each push by rereading them with this crate, by an independent FITS
reader, and by an independent XML parser over every XISF header.
[`CONTRIBUTING.md`](https://github.com/macourteau/astroframe-rs/blob/main/CONTRIBUTING.md) lists
the external validators that run before a release.

### Where the corpus evidence comes from

The corpus is a local collection that is never committed: it carries observatory coordinates at
full precision, and not all of the frames are the maintainer's own. No CI lane may set
`ASTROFRAME_CORPUS`, and the build-and-test job fails if it is set. Most of it is the output of
production applications.

The XISF half is a complete matrix of 5 sample formats × 9 codec and shuffling combinations ×
4 checksum settings, 1080 frames in all. PixInsight wrote them from the FITS frames they came
from, which makes the FITS decode an independent oracle for the XISF one. The comparison covers
41.8 billion pixels across the pair: three of the five sample formats are bit-exact, and the
other two are inside a derived tolerance. The tile-compressed half is 120 `fpack`-written frames,
every one of which must decline cleanly.

The sweep enumerates the corpus root recursively, so any frames added to it are graded from the
day they land. A run walks 1542 frames: 1422 decode, 120 decline as tile-compressed, none fail.
It leaves out two groups:

- files broken on purpose, which belong to the tests that assert the rejection they expect
- 8 images whose blocks inflate to between 2.1 and 4.5 GB, which are opened and header-checked
  but not decoded, because decoding them would cost more than the rest of the corpus combined

PixInsight cannot export two of the variants. It splits a block only when it exceeds the codec's
own input ceiling, which is gigabytes, and no hint asks for a lower one. It also refuses a 64-bit
integer sample format outright. Those variants are covered by frames whose containers are
assembled here, from streams that each come from their own compressor and are round-tripped byte
for byte through its decompressor:

- 79 subblocked frames across 8 codec and shuffling combinations, with subblock counts from 2 to
  192. The frames that do straddle PixInsight's split threshold are the 8 that the sweep reads
  header-only.
- 19 XISF `UInt64` frames beside 3 FITS `BITPIX = 64` frames.

The 19 `UInt64` frames are the evidence for 64-bit XISF pixels, since the fixtures exercise 64-bit
arithmetic only through the normalization primitive and the geometry caps. They span the four
codecs with and without byte shuffling, the three block checksums, subblocked and unsubblocked
blocks, both byte orders, both pixel storages, and a declared `bounds` against the format default.
Most carry values chosen to stress the arithmetic, so they do not look like images: `2⁵³ ± 1`,
`2⁶³`, an exact `f32` midpoint and its double-rounding neighbour, and `2⁶⁴ − 1`.

Separately, a validation run of 0.2.0 over 163 public-archive frames from ESO, MAST, IRSA, SDSS
and SkyView walked 512 image positions: 410 decoded, 102 declined with a stated reason, none
failed. Every decoded position was byte-identical to an independent decoder over the raw sample
bytes. That run is a maintainer's record and not a test in this repository.

## Documentation

- [The crate documentation](https://docs.rs/astroframe) is the API reference, with a chapter on
  reading and one on writing.
- [The design document](https://github.com/macourteau/astroframe-rs/blob/main/docs/design/2026-08-18-astroframe-library.md)
  is the specification this crate is graded against, and records why each rule is what it is.
- [The write design](https://github.com/macourteau/astroframe-rs/blob/main/docs/design/2026-12-12-astroframe-write.md)
  does the same for writing: the plan, the conformance setting, the residency table and every
  rule the writer follows.
- [`docs/implementation-decisions.md`](https://github.com/macourteau/astroframe-rs/blob/main/docs/implementation-decisions.md)
  records the choices the design left to the implementer.
- [`docs/intentional-patterns.md`](https://github.com/macourteau/astroframe-rs/blob/main/docs/intentional-patterns.md)
  explains code that looks wrong and is not.
- [`CONTRIBUTING.md`](https://github.com/macourteau/astroframe-rs/blob/main/CONTRIBUTING.md)
  lists what to run before opening a pull request.

## Licence

`MIT OR Apache-2.0`, at your option. See [`LICENSE-MIT`](LICENSE-MIT) and
[`LICENSE-APACHE`](LICENSE-APACHE).
