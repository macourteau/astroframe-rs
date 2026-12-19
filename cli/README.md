# astroframe-cli

`astroframe` converts astronomical image frames between FITS and XISF from the command
line, and shows what they hold. It is built on the [`astroframe`](https://crates.io/crates/astroframe) library.

```sh
# Each .xisf goes beside its .fits.
astroframe convert *.fits --to xisf

# Compressed, with checksums, into another directory.
astroframe convert *.fits --to xisf --codec zstd --shuffle --checksum sha-256 --out-dir converted

# Which of these would lose something as FITS? Nothing is written.
astroframe convert *.xisf --to fits --strict --dry-run

# What is in these?
astroframe info *.fits *.xisf
```

## Converting

Samples are written exactly as they were read unless you pass `--lossy`. Every image of a frame is
carried, with its keywords and properties. What the target format cannot hold is counted on the
input's line of output, and `--verbose` lists each item with the reason.

An output that exists is kept unless you pass `--force`. A frame given to the run is never replaced,
even with `--force`: the input whose output would have that name is skipped.
An output gets its name only once it is complete, so an interrupted run leaves no half-written
frame under it.

`astroframe convert --help` describes every option. Some frames need one:

| Frame | Option |
| --- | --- |
| Floating-point FITS to XISF, which has to state the range of the samples | `--bounds 0:1`, or the range yours has |
| Signed-integer FITS to XISF, which has no signed samples | `--lossy float32` |
| A FITS cube whose three planes are colours | `--rgb`, or the XISF file says nothing about colour |
| XISF to FITS, when a property should become a keyword | `--map Observation:Object:Name=OBJECT` |

## Showing what a frame holds

`astroframe info` reads headers and never pixels, so it is quick on large frames.

```text
$ astroframe info m31.xisf
m31.xisf: XISF, 1 image
  image 0
    geometry    6248 x 4176, 3 channels
    samples     float32
    range       0 to 1 (stated by the file)
    colour      rgb
    storage     planar
    keywords    42
    properties  17
```

`samples` is the type the file stores. FITS stores unsigned integers as signed ones with an offset,
and `range` is what the samples mean once the offset is applied: an unsigned 16-bit FITS image is
`int16`, from 0 to 65535.

An image that cannot be read has a `declined` line with the reason, and the rest of the file is
still described.

Headers can say where and when a frame was taken, and by whom. Keyword and property values are
printed only with `--metadata`, which lists every keyword and property. Without it, `…` stands for
what a reason quotes from the frame.

### JSON

`--json` prints one JSON document for the run, and nothing else, on standard output. Why an input
could not be read is also said on standard error. The document is compact, with each input on a line
of its own; `astroframe info --json light.fits | jq` prints it like this:

```json
{
  "format_version": 1,
  "inputs": [
    {
      "path": "light.fits",
      "format": "fits",
      "error": null,
      "images": [
        {
          "geometry": {
            "width": 4,
            "height": 3,
            "channels": 1
          },
          "sample_type": "int16",
          "range": {
            "low": "0",
            "high": "65535",
            "source": "format_default"
          },
          "color_space": null,
          "cfa": null,
          "pixel_storage": "planar",
          "keyword_count": 9,
          "property_count": 0,
          "declined": null,
          "keywords": null,
          "properties": null
        }
      ]
    }
  ]
}
```

Every field is always present, and `null` when there is nothing to say. JSON numbers are whole and
small. Anything that can be larger than 32 bits or have a fraction is a string, so that no reader
rounds it. A later version can add fields, and values to any field that lists its values here, so
ignore what you do not know.

| In | Field | Value |
| --- | --- | --- |
| document | `format_version` | `1` |
| | `inputs` | An entry per FRAME, in the order given |
| input | `path` | The name as given, with U+FFFD for what is not Unicode |
| | `format` | `fits` or `xisf`; `null` if the input could not be identified |
| | `error` | Why the input was not read, or not to its end: an object with `class` and `reason` |
| | `images` | An entry per image, up to any error. An input can hold none |
| image | `geometry` | `width`, `height` and `channels`, as numbers |
| | `sample_type` | `uint8`, `uint16`, `uint32`, `uint64`, `int16`, `int32`, `int64`, `float32` or `float64`, as stored |
| | `range` | `low` and `high`, the values of black and white, as strings; and `source`. `null` on a declined image |
| | `color_space` | XISF: `gray` or `rgb` |
| | `cfa` | XISF: the colour filter array's `width`, `height` and `pattern`, such as `RGGB`. Without `--metadata`, `pattern` is `null` if it is not a valid one |
| | `pixel_storage` | `planar` or `normal` (the channels of a pixel together) |
| | `keyword_count`, `property_count` | Numbers |
| | `declined` | Why the image cannot be read: an object with `class` and `reason` |
| | `keywords`, `properties` | Lists, in the order of the file; `null` without `--metadata` |
| keyword | `name`, `value` | As in the file, without the quotes of a string |
| | `comment` | Also the text of a `COMMENT` or a `HISTORY` |
| | `kind` | `string`, `literal` (a number, a logical value or nothing) or `commentary` (no value) |
| | `origin` | `image`, `primary_header` (FITS: not the extension's own) or `reference` (XISF: shared between images) |
| property | `id`, `format`, `comment` | As in the file |
| | `type` | As XISF 1.0 spells it, such as `Float64` |
| | `value` | The text in the file, whatever the type |
| | `block` | A value kept as a data block, described and not read: `length`, or `rows` and `columns`, and `position` in the file, as strings; and `byte_order`, `little` or `big` |
| | `unavailable` | `external` (a block outside the file) or `invalid` (a block whose description is invalid) |
| | `scope` | `image` or `metadata` (the whole file) |

A property has exactly one of `value`, `block` and `unavailable`.

The `source` of a range is `format_default`, `declared` (the file states it), `undefined` (FITS
defines none for these samples) or `invalid` (the file states none that can be used). With the last
two, `low` and `high` are `null`.

The `class` of an error or a declined image is `malformed`, `unsupported`, `limit_exceeded` or
`checksum_mismatch`. An error can also be `io`, when the operating system failed and the run
stopped, or `not_read`, for the inputs after that one. `reason` is for people, and its wording is
not stable.

## Exit status

| Status | Meaning |
| --- | --- |
| 0 | Every input was converted, or every image described |
| 1 | At least one input was skipped, or one input or image declined; the others were dealt with |
| 2 | The command line is wrong, and nothing was opened |
| 3 | The operating system failed, and the run stopped. Standard output that cannot be written is one such failure, so `astroframe info ... \| head` can end this way |

## File names

File names need not be UTF-8. On Windows the command expands `*` and `?` in frame names itself,
quoted or not, because `cmd` and PowerShell do not.

## Building

From a checkout of the [repository](https://github.com/macourteau/astroframe-rs), with Rust 1.88 or
later:

```sh
cargo install --locked --path cli
```

That needs a C compiler, for the encoder that writes zstd. `--no-default-features` leaves it out;
zstd is still read.

`cargo install` installs the program alone. The man pages are in `man/`, and the completions for bash,
zsh, fish and PowerShell in `completions/`, here and in the package on crates.io.

## Versions

The command has the version of the library it is built with, and both are released together with the
C interface. A version that breaks any of the three counts as breaking for all of them, so the
[changelog](https://github.com/macourteau/astroframe-rs/blob/main/CHANGELOG.md) says which one it was.

A change to the command is breaking when it alters or removes an option, an exit status or a JSON field, or when it
alters what a written file decodes to or which inputs are refused or lose metadata. The wording of messages can
change in any version.

## Licence

`MIT OR Apache-2.0`.
