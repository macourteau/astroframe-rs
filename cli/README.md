# astroframe-cli

`astroframe` converts astronomical image frames between **FITS** and **XISF** from the command
line. It is built on the [`astroframe`](https://crates.io/crates/astroframe) library.

```sh
# Each .xisf goes beside its .fits.
astroframe convert *.fits --to xisf

# Compressed, with checksums, into another directory.
astroframe convert *.fits --to xisf --codec zstd --shuffle --checksum sha-256 --out-dir converted

# Which of these would lose something as FITS? Nothing is written.
astroframe convert *.xisf --to fits --strict --dry-run
```

Samples are written exactly as they were read unless you pass `--lossy`. Every image of a frame is
carried, with its keywords and properties. What the target format cannot hold is counted on the
input's line of output, and `--verbose` lists each item with the reason.

An output that exists is kept unless you pass `--force`, and a frame is never written over itself.
An output gets its name only once it is complete, so an interrupted run leaves no half-written
frame under it.

`astroframe convert --help` describes every option. Some frames need one:

| Frame | Option |
| --- | --- |
| Floating-point FITS to XISF, which has to state the range of the samples | `--bounds 0:1`, or the range yours has |
| Signed-integer FITS to XISF, which has no signed samples | `--lossy float32` |
| A FITS cube whose three planes are colours | `--rgb`, or the XISF file says nothing about colour |
| XISF to FITS, when a property should become a keyword | `--map Observation:Object:Name=OBJECT` |

## Exit status

| Status | Meaning |
| --- | --- |
| 0 | Every input was converted |
| 1 | At least one input was skipped; the others were converted |
| 2 | The command line is wrong, and nothing was opened |
| 3 | The operating system failed, and the run stopped |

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

## Versions

A change is breaking when it alters or removes an option or an exit status, or when it alters what
a written file decodes to or which inputs are refused or lose metadata. The wording of messages can
change in any version.

## Licence

`MIT OR Apache-2.0`.
