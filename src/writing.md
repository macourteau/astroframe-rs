# Writing

The writer produces FITS image HDUs and monolithic XISF units from native samples and a
description of each image, to any `std::io::Write` sink. It writes only what this crate's reader
decodes. Before a byte is written, it tells you whether the output will reread as described.

**The writer writes what the caller states.** No sample is converted unless the caller attaches
a [`SampleConverter`]. With none, every sample reaches the file as the bits supplied, in the
target's byte order, or through the FITS Table 11 flip that stores a `U16` image as
`BITPIX = 16` under `BZERO = 32768`.

Keyword and property text is written as given, never reformatted, re-quoted, case-folded, trimmed
or truncated; a [`Keyword`]'s [`ValueKind`] chooses how it is serialized. The writer adds only the
structure each format requires and, in XISF, the `XISF:` `Metadata` properties it generates.
Anything that cannot be written as stated is reported as a finding of the plan.

## Three steps: a description, a plan, a writer

1. A [`Document`] holds [`ImageSpec`]s in order, with the keywords and properties that belong to
   the file. Describing an output commits nothing.
2. [`WriteOptions::plan`] turns it into a [`WritePlan`], which fixes the encoding and says what
   would be lost and how much memory the write needs.
3. One of the three openers, [`WritePlan::sequential`], [`WritePlan::seekable`] or
   [`WritePlan::create`], turns the plan into a [`Writer`], which puts bytes in the sink.

A writer can only be built from a plan, so the plan you inspected is the plan that runs.

```
use astroframe::{Document, Format, ImageSpec, Keyword, SampleFormat, SampleSlice, WriteOptions};

# fn main() -> astroframe::Result<()> {
let mut image = ImageSpec::new(4, 2, 1, SampleFormat::U16)?;
image.keywords_mut().push(Keyword::string("OBJECT", "a test pattern"));
image.keywords_mut().push(Keyword::literal("EXPTIME", "30.0").with_comment("[s] exposure"));
let document = Document::from(image);
let samples: Vec<u16> = (0..8).map(|i| i * 8000).collect();

let plan = WriteOptions::new(Format::Fits).plan(&document);
if plan.is_refused() {
    // A build without the `fits` feature refuses the plan for the build, and says so.
    eprintln!("skipped:\n{}", plan.report());
    return Ok(());
}
assert!(plan.is_lossless());

let mut writer = plan.sequential(Vec::new())?;
writer.write_image(SampleSlice::U16(&samples))?;
let (file, report) = writer.finish()?;
assert_eq!(file.len() % 2880, 0);
assert_eq!(report.bytes_written(), Some(file.len() as u64));
# Ok(()) }
```

[`WriteOptions::write`] and [`WriteOptions::write_file`] are the same three steps in one call
for a document of one image. A document of several images is written by one writer, one
[`Writer::write_image`] per image, or in runs through [`Writer::write_at`].

## The losslessness query

[`WriteOptions::plan`] never fails, and reads no sample, no clock and no sink. Everything that
cannot be written as stated is a [`Finding`] of its [`WriteReport`]: an [`Effect`] (refused, not
written, altered, converted, non-conforming or a note), a [`Cause`] and a [`Subject`], in
validation order. The plan answers from its findings alone:

| Predicate | True when |
| --- | --- |
| [`WritePlan::is_refused`] | Some finding is `Refused`: no file can be written |
| [`WritePlan::samples_lossless`] | A reread returns the samples supplied |
| [`WritePlan::metadata_lossless`] | A reread reports the metadata the plan's document states |
| [`WritePlan::is_lossless`] | Both of the above |
| [`WritePlan::is_verbatim`] | Lossless, and no converter changed anything |

[`WritePlan::require_lossless`] is the one strict form: it returns the plan, or an error whose
class follows the first finding that breaks it.

A refused plan touches nothing: every opener refuses it before the sink is written, and
[`WriteOptions::write_file`] before the file is created. A tool that copies a night's frames can
ask the plan first, and skip a frame with the plan's report as the message.

## Conformance: `Strict` and `Lenient`

[`WriteOptions::conformance`] decides, for the whole write, what happens to an item the target's
specification does not allow. Under [`Conformance::Strict`], the default, the output conforms to
FITS Standard 4.0 or XISF 1.0: such an item is left out and reported, or refuses the plan when it
is an image attribute. Under [`Conformance::Lenient`] it is written as stated when this crate's
reader reads it back as stated, and reported as [`Effect::NonConforming`]; an item the reader
would not read back is treated as under `Strict`.

The setting governs what your metadata may say, and never the structure the writer owns. A
document whose `Strict` plan has no finding that names the setting is therefore written as the
same bytes under either value.

## What the writer holds

[`WritePlan::residency`] is the write-side counterpart of [`Header::granularity`]: before an
opener is chosen, it says how much the writer will hold on a [`SinkKind`] when samples arrive
as a [`Supply`] says. A document has one [`Residency`] class, the first of these that applies:

- `Unit`: some stored block is held until [`Writer::finish`].
- `Image`: an image-sized buffer is held while its image is written.
- `Streaming`: neither.

[`Residency::bytes`] bounds what the writer allocates. It leaves out your sample buffers and the
description, including its property block bytes, and it counts every held block at its
uncompressed size.

The table uses these symbols:

- `H`: the header text and metadata
- `R`: the 256 KiB run buffer
- `S`: one image in stored order, and `ΣS` the images summed
- `n`: a subblock's size
- `B(n)`: the output buffer handed to an encoder for `n` bytes of input
- `E`: what the encoder allocates beyond that buffer, for the codec and level in force

| Output | `Seekable`, `Supply::Whole` | `Seekable`, `Supply::Runs` | `Sequential` |
| --- | --- | --- | --- |
| FITS | `Streaming`: `H + R` | the same | the same |
| FITS, `fits_checksum` | `Streaming`: `H + R` | the same | `Image`: `H + R` and the largest data unit |
| XISF, plain blocks, attached | `Streaming`: `H + R` | the same | the same |
| XISF, checksum only | `Streaming`: `H + R` | the same | `Unit`: `H + R + ΣS` |
| XISF, shuffled, `Auto` or `Whole` | `Image`: `H + S + B(S) + E` | the same | `Unit`: `H + ΣS + B(S) + E` |
| XISF, shuffled, `Bytes(n)` | `Streaming`: `H + n + B(n) + E` | `Image`: `H + S + n + B(n) + E` | `Unit`: `H + ΣS + n + B(n) + E`, plus `S` under `Supply::Runs` |
| XISF, unshuffled, `Auto` or `Bytes(n)` | `Streaming`: `H + n + B(n) + E` | the same | `Unit`: `H + ΣS + n + B(n) + E` |
| XISF, unshuffled, `Whole` | `Image`: `H + S + B(S) + E` | the same | `Unit`: `H + ΣS + B(S) + E` |
| XISF, embedded | `Unit`: as `Sequential`, with every block also in `H` as text, about `1.34 S` in Base64 and `2 S` in Base16 | the same | the same |

Some cases add to those figures:

| Cause | Adds | Class |
| --- | --- | --- |
| `Normal` storage fed `Planar`, or a planar target (FITS included) fed `RowInterleaved`, under `Supply::Runs` | `S`, released when the image completes | at least `Image` |
| `Normal` storage fed `RowInterleaved` | one row of every channel | unchanged |
| A sample converter applies to any image | a 256 KiB conversion scratch, once per writer; `S` is the converted image's | as the `Runs` column |

The commonest XISF configuration, a shuffled block under [`Subblocks::Auto`], compresses each
image in one call beside an output buffer sized for the worst case, so a 49 MB frame makes the
writer hold about twice that. If you need bounded memory with shuffled XISF, set
[`Subblocks::Bytes`] and supply the image whole to a seekable sink; the subblocks are then ones
that only a Revision 2 decoder reads. If you have a memory budget, compare the bound with it
before opening, and skip a frame that exceeds it.

## Versioning of written output

For written output the contract is what it decodes to and what the plan says, never the bytes.

These changes are breaking:

- What a reread reports for some document and options: a sample bit, a keyword or property tuple,
  an attribute, or the output of a built-in converter.
- A plan's verdict: what is refused, a finding's [`Effect`] or [`Cause`], a finding added or
  removed (a `Note` included), the order of the findings, the class of a refusal, or a name a
  [`Subject`] carries.

A change to the bytes written for a document is not breaking while every reread is unchanged.
Examples are an encoder upgrade, what a default level or `Subblocks::Auto` resolves to, element
order, and the version in `XISF:CreatorModule`. Every release changes written bytes, since the
version is in them.

[`Finding::detail`], a `Display` form, an error's text, a variant added to a `#[non_exhaustive]`
enum and a [`Residency::bytes`] figure are not part of the contract.
